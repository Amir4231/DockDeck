use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Utc;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;

use crate::config::AppConfig;
use crate::error::{AppError, AppResult};

const CACHE_TTL: Duration = Duration::from_secs(15 * 60);
const MAX_SNAPSHOTS: usize = 8;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateReleaseInfo {
    pub tag_name: String,
    pub version: String,
    pub name: String,
    pub body: String,
    pub html_url: String,
    pub published_at: String,
    pub binary_url: Option<String>,
    pub checksum_url: Option<String>,
    pub helper_url: Option<String>,
    pub doctor_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateStateFile {
    pub status: String,
    pub from_version: String,
    pub to_version: String,
    pub snapshot_id: String,
    pub message: String,
    pub updated_at: String,
    pub failure_tail: Option<String>,
}

impl Default for UpdateStateFile {
    fn default() -> Self {
        Self {
            status: "idle".to_string(),
            from_version: env!("CARGO_PKG_VERSION").to_string(),
            to_version: String::new(),
            snapshot_id: String::new(),
            message: String::new(),
            updated_at: String::new(),
            failure_tail: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotManifest {
    pub snapshot_id: String,
    pub created_at: String,
    pub version: String,
    pub reason: String,
    pub binary_name: String,
    pub binary_size_bytes: u64,
    pub binary_sha256: String,
    pub db_size_bytes: u64,
    pub db_sha256: String,
    pub has_env: bool,
    pub has_db: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SelfDiagnostics {
    pub version: String,
    pub platform: String,
    pub db_integrity_ok: bool,
    pub db_integrity_message: String,
    pub migrations_applied: i64,
    pub latest_migration: Option<String>,
    pub data_dir: String,
    pub backups_count: usize,
    pub backups_total_mb: f64,
    pub helper_installed: bool,
    pub doctor_installed: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct UpdateStatusResponse {
    pub current_version: String,
    pub repo: String,
    pub update_available: bool,
    pub latest_release: Option<UpdateReleaseInfo>,
    pub check_error: Option<String>,
    pub checked_at: String,
    pub can_self_update: bool,
    pub state: UpdateStateFile,
    pub last_log: String,
    pub snapshots: Vec<SnapshotManifest>,
    pub diagnostics: SelfDiagnostics,
}

#[derive(Clone)]
struct CachedReleaseCheck {
    latest: Option<UpdateReleaseInfo>,
    error: Option<String>,
    checked_at: String,
    fetched_at: Instant,
}

#[derive(Deserialize)]
struct GitHubReleaseApi {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<GitHubAssetApi>,
}

#[derive(Deserialize)]
struct GitHubAssetApi {
    name: String,
    browser_download_url: String,
}

#[derive(Clone)]
pub struct UpdaterService {
    http: Client,
    cache: Arc<Mutex<Option<CachedReleaseCheck>>>,
}

impl UpdaterService {
    pub fn new() -> Self {
        let http = Client::builder()
            .timeout(Duration::from_secs(60))
            .build()
            .unwrap_or_else(|_| Client::new());
        Self {
            http,
            cache: Arc::new(Mutex::new(None)),
        }
    }

    pub async fn check_latest_release(
        &self,
        repo: &str,
        gh_token: Option<&str>,
        force: bool,
    ) -> (Option<UpdateReleaseInfo>, Option<String>, String) {
        if !force {
            if let Ok(guard) = self.cache.lock() {
                if let Some(ref cached) = *guard {
                    if cached.fetched_at.elapsed() < CACHE_TTL {
                        return (
                            cached.latest.clone(),
                            cached.error.clone(),
                            cached.checked_at.clone(),
                        );
                    }
                }
            }
        }

        let url = format!("https://api.github.com/repos/{}/releases/latest", repo.trim());
        let mut req = self
            .http
            .get(&url)
            .header("User-Agent", format!("DockDeck/{}", env!("CARGO_PKG_VERSION")))
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28");
        if let Some(tok) = gh_token.filter(|s| !s.trim().is_empty()) {
            req = req.bearer_auth(tok.trim());
        }

        let checked_at = Utc::now().to_rfc3339();
        let (latest, error) = match req.send().await {
            Ok(resp) => {
                if resp.status().as_u16() == 404 {
                    (None, Some("No published GitHub releases found yet.".to_string()))
                } else if !resp.status().is_success() {
                    let status = resp.status();
                    let body = resp.text().await.unwrap_or_default();
                    (
                        None,
                        Some(format!(
                            "GitHub Releases check returned {} {}",
                            status,
                            body.chars().take(160).collect::<String>()
                        )),
                    )
                } else {
                    match resp.json::<GitHubReleaseApi>().await {
                        Ok(rel) => {
                            let version = rel.tag_name.trim().trim_start_matches('v').to_string();
                            let find_asset = |name: &str| -> Option<String> {
                                rel.assets
                                    .iter()
                                    .find(|a| a.name == name)
                                    .map(|a| a.browser_download_url.clone())
                            };
                            let rel_name = rel.name.unwrap_or_default();
                            let info = UpdateReleaseInfo {
                                tag_name: rel.tag_name,
                                version,
                                name: if rel_name.is_empty() {
                                    "Release".to_string()
                                } else {
                                    rel_name
                                },
                                body: rel.body.unwrap_or_default(),
                                html_url: rel.html_url.unwrap_or_default(),
                                published_at: rel.published_at.unwrap_or_default(),
                                binary_url: find_asset("dockdeck-linux-x86_64"),
                                checksum_url: find_asset("dockdeck-linux-x86_64.sha256"),
                                helper_url: find_asset("dockdeck-sysctl-helper.sh"),
                                doctor_url: find_asset("dockdeck-doctor.sh"),
                            };
                            (Some(info), None)
                        }
                        Err(e) => (None, Some(format!("Failed to parse release payload: {}", e))),
                    }
                }
            }
            Err(e) => (None, Some(format!("Failed to reach GitHub Releases: {}", e))),
        };

        if let Ok(mut guard) = self.cache.lock() {
            *guard = Some(CachedReleaseCheck {
                latest: latest.clone(),
                error: error.clone(),
                checked_at: checked_at.clone(),
                fetched_at: Instant::now(),
            });
        }

        (latest, error, checked_at)
    }

    pub async fn create_snapshot(
        &self,
        pool: &SqlitePool,
        config: &AppConfig,
        reason: &str,
    ) -> AppResult<SnapshotManifest> {
        let clean_reason = match reason {
            "pre-update" | "pre-rollback" | "manual" => reason,
            _ => "manual",
        };
        let ts = Utc::now().format("%Y%m%d-%H%M%S").to_string();
        let ver = env!("CARGO_PKG_VERSION");
        let snapshot_id = format!("{}-v{}-{}", ts, ver, clean_reason);
        validate_snapshot_id(&snapshot_id)?;

        let data_dir = config.data_dir();
        let backups_root = data_dir.join("backups");
        let snap_dir = backups_root.join(&snapshot_id);
        fs::create_dir_all(&snap_dir)
            .map_err(|e| AppError::Internal(anyhow::anyhow!("Create snapshot dir failed: {}", e)))?;

        // 1. Copy current running binary
        let exe_path = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("/usr/local/bin/dockdeck"));
        let bin_name = if cfg!(windows) {
            "dockdeck.exe"
        } else {
            "dockdeck"
        }
        .to_string();
        let bin_dst = snap_dir.join(&bin_name);
        let (binary_size_bytes, binary_sha256) = if exe_path.is_file() {
            fs::copy(&exe_path, &bin_dst)
                .map_err(|e| AppError::Internal(anyhow::anyhow!("Copy binary failed: {}", e)))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(&bin_dst, fs::Permissions::from_mode(0o755));
            }
            file_size_and_sha256(&bin_dst)?
        } else {
            (0, String::new())
        };

        // 2. Hot SQLite snapshot via VACUUM INTO (or fallback checkpoint + copy)
        let db_dst = snap_dir.join("dockdeck.db");
        let mut has_db = false;
        let mut db_size_bytes = 0;
        let mut db_sha256 = String::new();

        if config.sqlite_path().is_some() {
            let escaped = db_dst.to_string_lossy().replace('\'', "''");
            let vacuum_sql = format!("VACUUM INTO '{}'", escaped);
            if sqlx::query(&vacuum_sql).execute(pool).await.is_err() {
                // Fallback: checkpoint WAL and copy database file
                let _ = sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
                    .execute(pool)
                    .await;
                if let Some(src_db) = config.sqlite_path() {
                    if src_db.is_file() {
                        let _ = fs::copy(src_db, &db_dst);
                    }
                }
            }
            if db_dst.is_file() {
                has_db = true;
                let (sz, digest) = file_size_and_sha256(&db_dst)?;
                db_size_bytes = sz;
                db_sha256 = digest;
            }
        }

        // 3. Copy .env if present
        let env_src = data_dir.join(".env");
        let mut has_env = false;
        if env_src.is_file() {
            let env_dst = snap_dir.join(".env.bak");
            if fs::copy(&env_src, &env_dst).is_ok() {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = fs::set_permissions(&env_dst, fs::Permissions::from_mode(0o600));
                }
                has_env = true;
            }
        }

        let manifest = SnapshotManifest {
            snapshot_id: snapshot_id.clone(),
            created_at: Utc::now().to_rfc3339(),
            version: ver.to_string(),
            reason: clean_reason.to_string(),
            binary_name: bin_name,
            binary_size_bytes,
            binary_sha256,
            db_size_bytes,
            db_sha256,
            has_env,
            has_db,
        };

        let manifest_json = serde_json::to_string_pretty(&manifest)
            .map_err(|e| AppError::Internal(anyhow::anyhow!(e)))?;
        fs::write(snap_dir.join("manifest.json"), manifest_json)
            .map_err(|e| AppError::Internal(anyhow::anyhow!("Write manifest failed: {}", e)))?;

        prune_old_snapshots(&backups_root, MAX_SNAPSHOTS);

        Ok(manifest)
    }

    pub fn list_snapshots(&self, config: &AppConfig) -> Vec<SnapshotManifest> {
        let backups_root = config.data_dir().join("backups");
        let Ok(entries) = fs::read_dir(&backups_root) else {
            return Vec::new();
        };

        let mut list = Vec::new();
        for entry in entries.flatten() {
            let p = entry.path();
            if !p.is_dir() {
                continue;
            }
            let manifest_path = p.join("manifest.json");
            if let Ok(raw) = fs::read_to_string(&manifest_path) {
                if let Ok(m) = serde_json::from_str::<SnapshotManifest>(&raw) {
                    list.push(m);
                }
            }
        }

        list.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        list
    }

    pub fn delete_snapshot(&self, config: &AppConfig, snapshot_id: &str) -> AppResult<()> {
        validate_snapshot_id(snapshot_id)?;
        let dir = config.data_dir().join("backups").join(snapshot_id);
        if !dir.is_dir() {
            return Err(AppError::NotFound(format!(
                "Snapshot '{}' not found",
                snapshot_id
            )));
        }
        fs::remove_dir_all(&dir)
            .map_err(|e| AppError::Internal(anyhow::anyhow!("Failed to remove snapshot: {}", e)))?;
        Ok(())
    }

    pub async fn stage_update_assets(
        &self,
        config: &AppConfig,
        release: &UpdateReleaseInfo,
        gh_token: Option<&str>,
    ) -> AppResult<PathBuf> {
        let bin_url = release.binary_url.as_deref().ok_or_else(|| {
            AppError::BadGateway(format!(
                "Release {} does not contain asset 'dockdeck-linux-x86_64'",
                release.tag_name
            ))
        })?;

        let staging_dir = config.data_dir().join("updates").join("staging");
        fs::create_dir_all(&staging_dir)
            .map_err(|e| AppError::Internal(anyhow::anyhow!("Create staging dir failed: {}", e)))?;

        let staged_bin = staging_dir.join("dockdeck-linux-x86_64");
        let bytes = self.download_bytes(bin_url, gh_token).await?;

        if cfg!(target_os = "linux") && (bytes.len() < 4 || &bytes[0..4] != b"\x7fELF") {
            return Err(AppError::BadGateway(
                "Downloaded binary failed ELF magic header verification".into(),
            ));
        }

        if let Some(ref csum_url) = release.checksum_url {
            let csum_bytes = self.download_bytes(csum_url, gh_token).await?;
            let csum_txt = String::from_utf8_lossy(&csum_bytes);
            let expected = parse_sha256_sum_text(&csum_txt).ok_or_else(|| {
                AppError::BadGateway("Could not parse .sha256 release checksum file".into())
            })?;
            let actual = hex::encode(Sha256::digest(&bytes));
            if !actual.eq_ignore_ascii_case(&expected) {
                return Err(AppError::BadGateway(format!(
                    "SHA-256 mismatch on downloaded release (expected {}, got {})",
                    expected, actual
                )));
            }
        }

        fs::write(&staged_bin, &bytes)
            .map_err(|e| AppError::Internal(anyhow::anyhow!("Write staged binary failed: {}", e)))?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&staged_bin, fs::Permissions::from_mode(0o755));
        }

        // Best-effort download of updated helper & dockdeck-doctor scripts
        if let Some(ref helper_url) = release.helper_url {
            if let Ok(b) = self.download_bytes(helper_url, gh_token).await {
                let text = String::from_utf8_lossy(&b).replace("\r\n", "\n");
                let p = staging_dir.join("dockdeck-sysctl-helper.sh");
                let _ = fs::write(&p, text.as_bytes());
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = fs::set_permissions(&p, fs::Permissions::from_mode(0o755));
                }
            }
        }

        if let Some(ref doc_url) = release.doctor_url {
            if let Ok(b) = self.download_bytes(doc_url, gh_token).await {
                let text = String::from_utf8_lossy(&b).replace("\r\n", "\n");
                let p = staging_dir.join("dockdeck-doctor.sh");
                let _ = fs::write(&p, text.as_bytes());
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = fs::set_permissions(&p, fs::Permissions::from_mode(0o755));
                }
            }
        }

        Ok(staged_bin)
    }

    async fn download_bytes(&self, url: &str, gh_token: Option<&str>) -> AppResult<Vec<u8>> {
        let mut req = self
            .http
            .get(url)
            .header("User-Agent", format!("DockDeck/{}", env!("CARGO_PKG_VERSION")));
        if let Some(tok) = gh_token.filter(|s| !s.trim().is_empty()) {
            req = req.bearer_auth(tok.trim());
        }
        let resp = req
            .send()
            .await
            .map_err(|e| AppError::BadGateway(format!("Download failed: {}", e)))?;
        if !resp.status().is_success() {
            return Err(AppError::BadGateway(format!(
                "Asset download returned HTTP {}",
                resp.status()
            )));
        }
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| AppError::BadGateway(format!("Read download stream failed: {}", e)))?;
        Ok(bytes.to_vec())
    }

    pub fn read_update_state(&self, config: &AppConfig) -> UpdateStateFile {
        let p = config.data_dir().join("updates").join("update-state.json");
        fs::read_to_string(p)
            .ok()
            .and_then(|s| serde_json::from_str::<UpdateStateFile>(&s).ok())
            .unwrap_or_default()
    }

    pub fn write_update_state(&self, config: &AppConfig, state: &UpdateStateFile) {
        let dir = config.data_dir().join("updates");
        let _ = fs::create_dir_all(&dir);
        let p = dir.join("update-state.json");
        if let Ok(json) = serde_json::to_string_pretty(state) {
            let _ = fs::write(p, json);
        }
    }

    pub fn read_last_log(&self, config: &AppConfig) -> String {
        let p = config.data_dir().join("updates").join("last-update.log");
        let Ok(raw) = fs::read_to_string(p) else {
            return String::new();
        };
        let lines: Vec<&str> = raw.lines().collect();
        let start = lines.len().saturating_sub(120);
        lines[start..].join("\n")
    }

    pub async fn run_diagnostics(
        &self,
        pool: &SqlitePool,
        config: &AppConfig,
        helper_installed: bool,
    ) -> SelfDiagnostics {
        let integrity_row: Result<(String,), sqlx::Error> =
            sqlx::query_as("PRAGMA integrity_check").fetch_one(pool).await;
        let (db_integrity_ok, db_integrity_message) = match integrity_row {
            Ok((msg,)) => (msg.eq_ignore_ascii_case("ok"), msg),
            Err(e) => (false, e.to_string()),
        };

        let migrations_applied: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM _sqlx_migrations WHERE success = 1")
            .fetch_one(pool)
            .await
            .unwrap_or(0);

        let latest_migration: Option<String> = sqlx::query_as::<_, (i64, String)>(
            "SELECT version, description FROM _sqlx_migrations WHERE success = 1 ORDER BY version DESC LIMIT 1",
        )
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .map(|(v, d)| format!("{:04}_{}", v, d));

        let data_dir = config.data_dir();
        let backups_root = data_dir.join("backups");
        let snapshots = self.list_snapshots(config);
        let total_bytes = dir_size_bytes(&backups_root);

        SelfDiagnostics {
            version: env!("CARGO_PKG_VERSION").to_string(),
            platform: std::env::consts::OS.to_string(),
            db_integrity_ok,
            db_integrity_message,
            migrations_applied,
            latest_migration,
            data_dir: data_dir.display().to_string(),
            backups_count: snapshots.len(),
            backups_total_mb: total_bytes as f64 / 1_048_576.0,
            helper_installed,
            doctor_installed: Path::new("/usr/local/bin/dockdeck-doctor").is_file(),
        }
    }
}

pub fn parse_semver(raw: &str) -> Option<(u64, u64, u64, bool)> {
    let cleaned = raw.trim().trim_start_matches(['v', 'V']);
    if cleaned.is_empty() {
        return None;
    }
    let (core, is_prerelease) = match cleaned.split_once('-') {
        Some((c, _)) => (c, true),
        None => (cleaned, false),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    Some((major, minor, patch, !is_prerelease))
}

pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    let (Some(cur), Some(cand)) = (parse_semver(current), parse_semver(candidate)) else {
        return false;
    };
    cand > cur
}

pub fn validate_snapshot_id(id: &str) -> AppResult<()> {
    if id.len() < 4
        || id.len() > 96
        || id.contains("..")
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(AppError::Validation(format!(
            "Invalid snapshot identifier '{}'",
            id
        )));
    }
    Ok(())
}

pub fn parse_sha256_sum_text(txt: &str) -> Option<String> {
    let token = txt.split_whitespace().next()?.trim();
    if token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(token.to_ascii_lowercase())
    } else {
        None
    }
}

fn file_size_and_sha256(path: &Path) -> AppResult<(u64, String)> {
    let mut f = fs::File::open(path)
        .map_err(|e| AppError::Internal(anyhow::anyhow!("Open file for hash failed: {}", e)))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65_536];
    let mut total: u64 = 0;
    loop {
        let n = f
            .read(&mut buf)
            .map_err(|e| AppError::Internal(anyhow::anyhow!("Read file for hash failed: {}", e)))?;
        if n == 0 {
            break;
        }
        total += n as u64;
        hasher.update(&buf[..n]);
    }
    Ok((total, hex::encode(hasher.finalize())))
}

fn dir_size_bytes(path: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    let mut total = 0;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            total += dir_size_bytes(&p);
        } else if let Ok(meta) = p.metadata() {
            total += meta.len();
        }
    }
    total
}

fn prune_old_snapshots(backups_root: &Path, keep: usize) {
    let Ok(entries) = fs::read_dir(backups_root) else {
        return;
    };
    let mut manifests: Vec<(String, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_dir() {
            continue;
        }
        let m_path = p.join("manifest.json");
        if let Ok(raw) = fs::read_to_string(&m_path) {
            if let Ok(m) = serde_json::from_str::<SnapshotManifest>(&raw) {
                manifests.push((m.created_at, p));
            }
        }
    }
    manifests.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, old_dir) in manifests.into_iter().skip(keep) {
        let _ = fs::remove_dir_all(old_dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_semver_comparison() {
        assert!(is_newer_version("0.1.0", "v0.2.0"));
        assert!(is_newer_version("0.2.0", "v0.10.0"));
        assert!(is_newer_version("0.2.0-rc1", "0.2.0"));
        assert!(!is_newer_version("0.2.0", "v0.2.0"));
        assert!(!is_newer_version("0.3.0", "0.2.9"));
    }

    #[test]
    fn test_snapshot_id_validation() {
        assert!(validate_snapshot_id("20261215-190000-v0.1.0-manual").is_ok());
        assert!(validate_snapshot_id("../escape").is_err());
        assert!(validate_snapshot_id("bad id").is_err());
        assert!(validate_snapshot_id("ab").is_err());
    }

    #[test]
    fn test_sha256_checksum_file_parser() {
        let line = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855  dockdeck-linux-x86_64\n";
        assert_eq!(
            parse_sha256_sum_text(line).as_deref(),
            Some("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855")
        );
        assert!(parse_sha256_sum_text("not-a-hash file").is_none());
    }

    #[test]
    fn test_github_release_null_fields_deserialize() {
        let raw = r#"{"tag_name":"v0.5.0","name":"v0.5.0","body":null,"html_url":"https://example.com","published_at":null,"assets":[]}"#;
        let parsed: GitHubReleaseApi = serde_json::from_str(raw).expect("deserialize null body");
        assert_eq!(parsed.tag_name, "v0.5.0");
        assert!(parsed.body.is_none());
    }
}
