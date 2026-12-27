use std::fs;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use anyhow::{Context, Result, bail};
use chrono::Utc;
use regex::Regex;
use serde::{Deserialize, Serialize};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

use crate::config::parse_master_key;
use crate::services::crypto::CryptoService;

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct DomainRewriteReport {
    pub old_domain: String,
    pub new_domain: String,
    pub dual_host: bool,
    pub settings_changed: Vec<String>,
    pub projects_changed: Vec<String>,
    pub changed_env_keys: Vec<String>,
    pub host_mappings: Vec<(String, String)>,
}

pub fn migration_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("migration")
}

pub fn standby_flag_path(data_dir: &Path) -> PathBuf {
    migration_dir(data_dir).join("standby.flag")
}

pub fn is_migration_standby(data_dir: &Path) -> bool {
    standby_flag_path(data_dir).exists()
}

pub fn set_migration_standby(data_dir: &Path, active: bool, reason: &str) -> Result<()> {
    let flag = standby_flag_path(data_dir);
    if active {
        if let Some(parent) = flag.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("Failed to create {}", parent.display()))?;
        }
        let payload = serde_json::json!({
            "active": true,
            "reason": reason,
            "updated_at": Utc::now().to_rfc3339(),
        });
        let tmp = flag.with_extension("flag.tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(&payload)?)
            .with_context(|| format!("Failed to write {}", tmp.display()))?;
        fs::rename(&tmp, &flag)
            .with_context(|| format!("Failed to finalize {}", flag.display()))?;
    } else if flag.exists() {
        fs::remove_file(&flag)
            .with_context(|| format!("Failed to remove {}", flag.display()))?;
    }
    Ok(())
}

/// Returns true if an env key looks like a credential, secret, key, token, or DB connection string
/// that must never be mutated automatically by domain rewriting.
pub fn is_secret_like_env_key(key: &str) -> bool {
    let upper = key.trim().to_ascii_uppercase();
    const EXACT_OR_SUFFIX: &[&str] = &[
        "_KEY",
        "_SECRET",
        "_TOKEN",
        "_PASSWORD",
        "_PASS",
        "_PWD",
        "_HASH",
        "_CERT",
        "_PEM",
        "_DSN",
        "DATABASE_URL",
        "REDIS_URL",
        "MONGO_URL",
        "MONGODB_URI",
        "MYSQL_URL",
        "POSTGRES_URL",
        "PRIVATE_KEY",
        "MASTER_KEY",
        "SECRET_KEY",
    ];
    if upper == "PASSWORD" || upper == "SECRET" || upper == "TOKEN" || upper == "KEY" {
        return true;
    }
    EXACT_OR_SUFFIX
        .iter()
        .any(|pat| upper == *pat || upper.ends_with(pat))
}

fn is_domain_label_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-'
}

fn is_domain_cont_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'.'
}

/// Rewrites exact domain/subdomain occurrences matching `old_domain` to `new_domain` (case-insensitive)
/// while refusing partial prefix/suffix matches (e.g., `notamirdevs.org` or `amirdevs.org.evil.com`).
pub fn rewrite_domain_in_text(input: &str, old_domain: &str, new_domain: &str) -> (String, bool) {
    let old_norm = old_domain.trim().trim_matches('.').to_ascii_lowercase();
    let new_norm = new_domain.trim().trim_matches('.').to_ascii_lowercase();
    if old_norm.is_empty() || new_norm.is_empty() || old_norm == new_norm {
        return (input.to_string(), false);
    }

    let haystack = input.as_bytes();
    let needle = old_norm.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    let mut changed = false;

    while i < haystack.len() {
        if i + needle.len() <= haystack.len()
            && haystack[i..i + needle.len()].eq_ignore_ascii_case(needle)
        {
            let before_ok = if i == 0 {
                true
            } else {
                let prev = haystack[i - 1];
                // Allowed before old_domain: start, '.', or any non-domain-label char
                prev == b'.' || !is_domain_label_char(prev)
            };
            let after_idx = i + needle.len();
            let after_ok = if after_idx >= haystack.len() {
                true
            } else {
                let next = haystack[after_idx];
                // Reject continuing domain characters (e.g. `.evil.com`, `-foo`, `x`)
                // Allow a single trailing dot only if followed by whitespace/quote/slash/end? Keep strict.
                !is_domain_cont_char(next)
            };

            if before_ok && after_ok {
                out.push_str(&new_norm);
                i = after_idx;
                changed = true;
                continue;
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    (out, changed)
}

/// Rewrites Traefik `Host(\`...\`)` rules in Compose or dynamic YAML.
/// In `dual_host` mode, keeps the old hostname alongside the new hostname (`Host(\`new\`) || Host(\`old\`)`)
/// and is idempotent across repeated runs.
pub fn rewrite_traefik_hosts_yaml(
    yaml: &str,
    old_domain: &str,
    new_domain: &str,
    dual_host: bool,
) -> (String, Vec<(String, String)>) {
    let old_norm = old_domain.trim().trim_matches('.').to_ascii_lowercase();
    let new_norm = new_domain.trim().trim_matches('.').to_ascii_lowercase();
    if old_norm.is_empty() || new_norm.is_empty() || old_norm == new_norm {
        return (yaml.to_string(), Vec::new());
    }

    let re = Regex::new(r"Host\(`([A-Za-z0-9._-]+)`\)").expect("valid host regex");
    let mut mappings: Vec<(String, String)> = Vec::new();
    let mut changed_any = false;

    let mut out_lines: Vec<String> = Vec::new();
    for line in yaml.split_inclusive('\n') {
        let mut line_out = line.to_string();
        if line.contains("Host(`") {
            let mut replacements: Vec<(std::ops::Range<usize>, String)> = Vec::new();
            for cap in re.captures_iter(line) {
                let full = cap.get(0).unwrap();
                let host = cap.get(1).unwrap().as_str();
                let host_lower = host.to_ascii_lowercase();
                let matches_old = host_lower == old_norm
                    || host_lower.ends_with(&format!(".{}", old_norm));
                if !matches_old {
                    continue;
                }
                let (new_host, was_changed) = rewrite_domain_in_text(host, &old_norm, &new_norm);
                if !was_changed {
                    continue;
                }
                let already_has_new = line.contains(&format!("Host(`{}`)", new_host));
                if dual_host && already_has_new {
                    continue;
                }
                let pair = (host_lower, new_host.clone());
                if !mappings.contains(&pair) {
                    mappings.push(pair);
                }
                let replacement = if dual_host {
                    format!("Host(`{}`) || Host(`{}`)", new_host, host)
                } else {
                    format!("Host(`{}`)", new_host)
                };
                replacements.push((full.range(), replacement));
            }
            if !replacements.is_empty() {
                changed_any = true;
                for (range, rep) in replacements.into_iter().rev() {
                    line_out.replace_range(range, &rep);
                }
            }
        }
        out_lines.push(line_out);
    }

    if !changed_any {
        return (yaml.to_string(), Vec::new());
    }
    (out_lines.concat(), mappings)
}

/// Safely decrypts & re-encrypts matching domain settings (`base_domain`, `public_url`),
/// Traefik `Host(...)` rules in `projects.custom_compose_yaml`, and opt-in non-secret
/// app URL `env_vars` using `master_key`.
pub async fn rewrite_db_domain(
    db_path: &Path,
    master_key: [u8; 32],
    old_domain: &str,
    new_domain: &str,
    dual_host: bool,
    rewrite_env_urls: bool,
) -> Result<DomainRewriteReport> {
    let old_norm = old_domain.trim().trim_matches('.').to_ascii_lowercase();
    let new_norm = new_domain.trim().trim_matches('.').to_ascii_lowercase();
    if old_norm.is_empty() || new_norm.is_empty() {
        bail!("old_domain and new_domain must be non-empty");
    }

    let mut report = DomainRewriteReport {
        old_domain: old_norm.clone(),
        new_domain: new_norm.clone(),
        dual_host,
        ..Default::default()
    };
    if old_norm == new_norm {
        return Ok(report);
    }

    let crypto = CryptoService::new(master_key);
    let url = format!("sqlite:{}?mode=rw", db_path.to_string_lossy().replace('\\', "/"));
    let opts = SqliteConnectOptions::from_str(&url)
        .with_context(|| format!("Invalid sqlite path {}", db_path.display()))?
        .create_if_missing(false);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(opts)
        .await
        .with_context(|| format!("Failed to open sqlite db {}", db_path.display()))?;

    let now = Utc::now().to_rfc3339();

    // 1. Encrypted settings (`base_domain`, `public_url`)
    for key in ["base_domain", "public_url"] {
        if let Some(blob) = sqlx::query_scalar::<_, Vec<u8>>(
            "SELECT value_encrypted FROM settings WHERE key = ?1",
        )
        .bind(key)
        .fetch_optional(&pool)
        .await?
        {
            if let Ok(plain) = crypto.decrypt(&blob) {
                let (updated, changed) = rewrite_domain_in_text(&plain, &old_norm, &new_norm);
                if changed {
                    let enc = crypto.encrypt(&updated)?;
                    sqlx::query(
                        "UPDATE settings SET value_encrypted = ?1, updated_at = ?2 WHERE key = ?3",
                    )
                    .bind(enc)
                    .bind(&now)
                    .bind(key)
                    .execute(&pool)
                    .await?;
                    report.settings_changed.push(key.to_string());
                }
            }
        }
    }

    // 2. Projects `custom_compose_yaml` Traefik Host(...) rules
    let projects: Vec<(i64, String, String)> =
        sqlx::query_as("SELECT id, slug, custom_compose_yaml FROM projects")
            .fetch_all(&pool)
            .await?;
    for (pid, slug, yaml) in projects {
        if yaml.trim().is_empty() {
            continue;
        }
        let (updated_yaml, maps) =
            rewrite_traefik_hosts_yaml(&yaml, &old_norm, &new_norm, dual_host);
        if updated_yaml != yaml {
            sqlx::query(
                "UPDATE projects SET custom_compose_yaml = ?1, updated_at = ?2 WHERE id = ?3",
            )
            .bind(&updated_yaml)
            .bind(&now)
            .bind(pid)
            .execute(&pool)
            .await?;
            report.projects_changed.push(slug);
            for pair in maps {
                if !report.host_mappings.contains(&pair) {
                    report.host_mappings.push(pair);
                }
            }
        }
    }

    // 3. Also record mappings from project_routes subdomains
    let subdomains: Vec<String> = sqlx::query_scalar("SELECT subdomain FROM project_routes")
        .fetch_all(&pool)
        .await
        .unwrap_or_default();
    for sub in subdomains {
        let s = sub.trim().to_ascii_lowercase();
        let (old_host, new_host) = if s.is_empty() || s == "@" {
            (old_norm.clone(), new_norm.clone())
        } else {
            (format!("{}.{}", s, old_norm), format!("{}.{}", s, new_norm))
        };
        let pair = (old_host, new_host);
        if !report.host_mappings.contains(&pair) {
            report.host_mappings.push(pair);
        }
    }

    // 4. Opt-in non-secret app URL env vars
    if rewrite_env_urls {
        let rows: Vec<(i64, String, Vec<u8>)> =
            sqlx::query_as("SELECT id, key, value_encrypted FROM env_vars")
                .fetch_all(&pool)
                .await?;
        for (id, key, blob) in rows {
            if is_secret_like_env_key(&key) {
                continue;
            }
            if let Ok(plain) = crypto.decrypt(&blob) {
                let (updated, changed) = rewrite_domain_in_text(&plain, &old_norm, &new_norm);
                if changed {
                    let enc = crypto.encrypt(&updated)?;
                    sqlx::query("UPDATE env_vars SET value_encrypted = ?1 WHERE id = ?2")
                        .bind(enc)
                        .bind(id)
                        .execute(&pool)
                        .await?;
                    if !report.changed_env_keys.contains(&key) {
                        report.changed_env_keys.push(key);
                    }
                }
            }
        }
    }

    pool.close().await;
    Ok(report)
}

fn read_master_key_from_env_file(env_path: &Path) -> Result<[u8; 32]> {
    let content = fs::read_to_string(env_path)
        .with_context(|| format!("Failed to read env file {}", env_path.display()))?;
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("MASTER_KEY=") {
            let val = rest.trim().trim_matches('"').trim_matches('\'');
            return parse_master_key(val);
        }
    }
    bail!("MASTER_KEY not found in {}", env_path.display())
}

/// Offline CLI handler for `dockdeck migrate-rewrite-domain --db <path> --env <path> --old <domain> --new <domain> [--dual-host] [--rewrite-env-urls]`.
pub async fn run_rewrite_domain_cli(args: &[String]) -> Result<()> {
    let mut db_path: Option<PathBuf> = None;
    let mut env_path: Option<PathBuf> = None;
    let mut old_domain: Option<String> = None;
    let mut new_domain: Option<String> = None;
    let mut dual_host = false;
    let mut rewrite_env_urls = false;

    let mut idx = 0;
    while idx < args.len() {
        match args[idx].as_str() {
            "--db" => {
                idx += 1;
                db_path = args.get(idx).map(PathBuf::from);
            }
            "--env" => {
                idx += 1;
                env_path = args.get(idx).map(PathBuf::from);
            }
            "--old" => {
                idx += 1;
                old_domain = args.get(idx).cloned();
            }
            "--new" => {
                idx += 1;
                new_domain = args.get(idx).cloned();
            }
            "--dual-host" => dual_host = true,
            "--rewrite-env-urls" => rewrite_env_urls = true,
            other => bail!("Unknown migrate-rewrite-domain flag: {}", other),
        }
        idx += 1;
    }

    let db_path = db_path.context("--db <path> is required")?;
    let env_path = env_path.context("--env <path> is required")?;
    let old_domain = old_domain.context("--old <domain> is required")?;
    let new_domain = new_domain.context("--new <domain> is required")?;

    let master_key = read_master_key_from_env_file(&env_path)?;
    let report = rewrite_db_domain(
        &db_path,
        master_key,
        &old_domain,
        &new_domain,
        dual_host,
        rewrite_env_urls,
    )
    .await?;

    println!("{}", serde_json::to_string(&report)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "dockdeck-mig-dom-{}-{}",
            name,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn test_standby_flag_roundtrip() {
        let dir = temp_dir("standby");
        assert!(!is_migration_standby(&dir));
        set_migration_standby(&dir, true, "cutover").unwrap();
        assert!(is_migration_standby(&dir));
        assert!(standby_flag_path(&dir).exists());
        set_migration_standby(&dir, false, "rollback").unwrap();
        assert!(!is_migration_standby(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_rewrite_domain_boundaries() {
        let (out, changed) =
            rewrite_domain_in_text("https://api.amirdevs.org/v1", "amirdevs.org", "newsite.my");
        assert!(changed);
        assert_eq!(out, "https://api.newsite.my/v1");

        let (out_bare, changed_bare) =
            rewrite_domain_in_text("amirdevs.org", "amirdevs.org", "newsite.my");
        assert!(changed_bare);
        assert_eq!(out_bare, "newsite.my");

        let (out_prefix, changed_prefix) =
            rewrite_domain_in_text("https://notamirdevs.org", "amirdevs.org", "newsite.my");
        assert!(!changed_prefix);
        assert_eq!(out_prefix, "https://notamirdevs.org");

        let (out_suffix, changed_suffix) =
            rewrite_domain_in_text("https://amirdevs.org.evil.com", "amirdevs.org", "newsite.my");
        assert!(!changed_suffix);
        assert_eq!(out_suffix, "https://amirdevs.org.evil.com");
    }

    #[test]
    fn test_secret_env_key_detection() {
        for key in [
            "API_KEY",
            "WEBHOOK_SECRET",
            "CF_TOKEN",
            "DB_PASSWORD",
            "DATABASE_URL",
            "REDIS_URL",
            "PWD_HASH",
            "PRIVATE_CERT",
        ] {
            assert!(is_secret_like_env_key(key), "expected secret: {key}");
        }
        for key in [
            "APP_URL",
            "NEXT_PUBLIC_SITE_URL",
            "CORS_ORIGIN",
            "FRONTEND_DOMAIN",
            "ALLOWED_HOSTS",
        ] {
            assert!(!is_secret_like_env_key(key), "expected non-secret: {key}");
        }
    }

    #[test]
    fn test_rewrite_traefik_dual_host() {
        let yaml = r#"labels:
  - "traefik.http.routers.n8n.rule=Host(`n8n.amirdevs.org`)"
"#;
        let (dual, maps) = rewrite_traefik_hosts_yaml(yaml, "amirdevs.org", "newsite.my", true);
        assert!(dual.contains("Host(`n8n.newsite.my`) || Host(`n8n.amirdevs.org`)"));
        assert_eq!(
            maps,
            vec![("n8n.amirdevs.org".to_string(), "n8n.newsite.my".to_string())]
        );

        let (dual_again, maps_again) =
            rewrite_traefik_hosts_yaml(&dual, "amirdevs.org", "newsite.my", true);
        assert_eq!(dual_again, dual);
        assert!(maps_again.is_empty());

        let (replaced, maps_rep) =
            rewrite_traefik_hosts_yaml(yaml, "amirdevs.org", "newsite.my", false);
        assert!(replaced.contains("Host(`n8n.newsite.my`)"));
        assert!(!replaced.contains("Host(`n8n.amirdevs.org`)"));
        assert_eq!(
            maps_rep,
            vec![("n8n.amirdevs.org".to_string(), "n8n.newsite.my".to_string())]
        );
    }

    #[tokio::test]
    async fn test_rewrite_db_domain_encrypted_settings_and_env() {
        let dir = temp_dir("db");
        let db_path = dir.join("dockdeck.db");
        let master_key = [42u8; 32];
        let crypto = CryptoService::new(master_key);

        let opts = SqliteConnectOptions::from_str(&format!(
            "sqlite:{}?mode=rwc",
            db_path.to_string_lossy().replace('\\', "/")
        ))
        .unwrap()
        .create_if_missing(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await
            .unwrap();
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();

        let now = "2026-12-27T00:00:00Z";
        sqlx::query("INSERT INTO settings (key, value_encrypted, updated_at) VALUES (?1, ?2, ?3)")
            .bind("base_domain")
            .bind(crypto.encrypt("amirdevs.org").unwrap())
            .bind(now)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO settings (key, value_encrypted, updated_at) VALUES (?1, ?2, ?3)")
            .bind("public_url")
            .bind(crypto.encrypt("https://panel.amirdevs.org").unwrap())
            .bind(now)
            .execute(&pool)
            .await
            .unwrap();

        let compose = "services:\n  app:\n    labels:\n      - \"traefik.http.routers.demo.rule=Host(`demo.amirdevs.org`)\"\n";
        let res = sqlx::query(
            "INSERT INTO projects (name, slug, custom_compose_yaml, webhook_secret_hash, webhook_token_encrypted, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )
        .bind("Demo")
        .bind("demo")
        .bind(compose)
        .bind("hash")
        .bind(crypto.encrypt("wh").unwrap())
        .bind(now)
        .bind(now)
        .execute(&pool)
        .await
        .unwrap();
        let pid = res.last_insert_rowid();

        sqlx::query(
            "INSERT INTO env_vars (project_id, key, value_encrypted, is_build_arg) VALUES (?1, ?2, ?3, 0)",
        )
        .bind(pid)
        .bind("APP_URL")
        .bind(crypto.encrypt("https://demo.amirdevs.org").unwrap())
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO env_vars (project_id, key, value_encrypted, is_build_arg) VALUES (?1, ?2, ?3, 0)",
        )
        .bind(pid)
        .bind("API_SECRET")
        .bind(crypto.encrypt("sec-demo.amirdevs.org").unwrap())
        .execute(&pool)
        .await
        .unwrap();
        pool.close().await;

        let report =
            rewrite_db_domain(&db_path, master_key, "amirdevs.org", "newsite.my", true, true)
                .await
                .unwrap();
        assert!(report.settings_changed.contains(&"base_domain".to_string()));
        assert!(report.settings_changed.contains(&"public_url".to_string()));
        assert_eq!(report.projects_changed, vec!["demo".to_string()]);
        assert_eq!(report.changed_env_keys, vec!["APP_URL".to_string()]);

        let check = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(
                SqliteConnectOptions::from_str(&format!(
                    "sqlite:{}?mode=ro",
                    db_path.to_string_lossy().replace('\\', "/")
                ))
                .unwrap(),
            )
            .await
            .unwrap();

        let bd: Vec<u8> =
            sqlx::query_scalar("SELECT value_encrypted FROM settings WHERE key = 'base_domain'")
                .fetch_one(&check)
                .await
                .unwrap();
        assert_eq!(crypto.decrypt(&bd).unwrap(), "newsite.my");

        let pu: Vec<u8> =
            sqlx::query_scalar("SELECT value_encrypted FROM settings WHERE key = 'public_url'")
                .fetch_one(&check)
                .await
                .unwrap();
        assert_eq!(crypto.decrypt(&pu).unwrap(), "https://panel.newsite.my");

        let app_url: Vec<u8> =
            sqlx::query_scalar("SELECT value_encrypted FROM env_vars WHERE key = 'APP_URL'")
                .fetch_one(&check)
                .await
                .unwrap();
        assert_eq!(crypto.decrypt(&app_url).unwrap(), "https://demo.newsite.my");

        let api_sec: Vec<u8> =
            sqlx::query_scalar("SELECT value_encrypted FROM env_vars WHERE key = 'API_SECRET'")
                .fetch_one(&check)
                .await
                .unwrap();
        assert_eq!(crypto.decrypt(&api_sec).unwrap(), "sec-demo.amirdevs.org");

        let comp: String =
            sqlx::query_scalar("SELECT custom_compose_yaml FROM projects WHERE slug = 'demo'")
                .fetch_one(&check)
                .await
                .unwrap();
        assert!(comp.contains("Host(`demo.newsite.my`) || Host(`demo.amirdevs.org`)"));

        check.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }
}
