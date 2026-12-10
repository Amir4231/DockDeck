use std::sync::LazyLock;

use regex::Regex;

use crate::error::{AppError, AppResult};

static SLUG_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-z0-9-]+$").expect("valid slug regex"));
static SERVICE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[a-zA-Z0-9_-]+$").expect("valid service regex"));
static ENV_KEY_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z_][A-Za-z0-9_]*$").expect("valid env key regex"));
static DOMAIN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[a-z0-9]([a-z0-9-]*[a-z0-9])?(\.[a-z0-9]([a-z0-9-]*[a-z0-9])?)+$")
        .expect("valid domain regex")
});
static IMAGE_TAG_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_.-]{1,128}$").expect("valid image tag regex"));

pub fn validate_slug(slug: &str) -> AppResult<()> {
    if slug.is_empty() || slug.len() > 63 {
        return Err(AppError::Validation(
            "Slug must be between 1 and 63 characters".into(),
        ));
    }
    if slug.starts_with('-') || slug.ends_with('-') {
        return Err(AppError::Validation(
            "Slug cannot start or end with a hyphen".into(),
        ));
    }
    if !SLUG_RE.is_match(slug) {
        return Err(AppError::Validation(
            "Slug must contain only lowercase letters, numbers, and hyphens (^[a-z0-9-]+$)".into(),
        ));
    }
    Ok(())
}

/// Normalizes a subdomain string: trims, lowercases, and maps `"@"` to `""` (root/apex domain).
pub fn normalize_subdomain(subdomain: &str) -> String {
    let clean = subdomain.trim().to_ascii_lowercase();
    if clean == "@" {
        String::new()
    } else {
        clean
    }
}

/// Formats a route's FQDN: `amirdevs.org` when subdomain is blank/`@`, otherwise `{sub}.{domain}`.
pub fn format_route_fqdn(subdomain: &str, base_domain: &str) -> String {
    let sub = normalize_subdomain(subdomain);
    let domain = base_domain.trim().to_ascii_lowercase();
    if sub.is_empty() {
        domain
    } else {
        format!("{}.{}", sub, domain)
    }
}

pub fn validate_subdomain(subdomain: &str) -> AppResult<()> {
    let clean = normalize_subdomain(subdomain);
    if clean.is_empty() {
        return Ok(());
    }
    if clean.len() > 63 {
        return Err(AppError::Validation(
            "Subdomain must be 63 characters or fewer".into(),
        ));
    }
    if clean.starts_with('-') || clean.ends_with('-') {
        return Err(AppError::Validation(
            "Subdomain cannot start or end with a hyphen".into(),
        ));
    }
    if !SLUG_RE.is_match(&clean) {
        return Err(AppError::Validation(
            "Subdomain must contain only lowercase letters, numbers, and hyphens (^[a-z0-9-]+$)"
                .into(),
        ));
    }
    Ok(())
}

pub fn validate_service_name(service: &str) -> AppResult<()> {
    if service.is_empty() || service.len() > 63 || !SERVICE_RE.is_match(service) {
        return Err(AppError::Validation(
            "Container service name must contain only letters, numbers, underscores, or hyphens"
                .into(),
        ));
    }
    Ok(())
}

pub fn validate_port(port: i64) -> AppResult<u16> {
    if !(1..=65535).contains(&port) {
        return Err(AppError::Validation(
            "Internal port must be between 1 and 65535".into(),
        ));
    }
    Ok(port as u16)
}

pub fn validate_env_key(key: &str) -> AppResult<()> {
    if key.is_empty() || key.len() > 128 || !ENV_KEY_RE.is_match(key) {
        return Err(AppError::Validation(format!(
            "Invalid environment variable key '{}': must start with a letter or underscore and contain only letters, numbers, and underscores",
            key
        )));
    }
    Ok(())
}

pub fn validate_base_domain(domain: &str) -> AppResult<()> {
    let clean = domain.trim().to_ascii_lowercase();
    if clean.len() > 253 || !DOMAIN_RE.is_match(&clean) {
        return Err(AppError::Validation(
            "Base domain must be a valid hostname (for example, amirdevs.org)".into(),
        ));
    }
    Ok(())
}

pub fn validate_image_tag(tag: &str) -> AppResult<()> {
    if !IMAGE_TAG_RE.is_match(tag) {
        return Err(AppError::Validation(
            "Image tag contains invalid characters".into(),
        ));
    }
    Ok(())
}

pub fn parse_memory_limit_mb(raw: &str) -> AppResult<Option<i64>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let val: i64 = trimmed.parse().map_err(|_| {
        AppError::Validation("Memory limit must be a whole number in MB (e.g., 512)".into())
    })?;
    if !(32..=65536).contains(&val) {
        return Err(AppError::Validation(
            "Memory limit must be between 32 MB and 65536 MB (64 GB)".into(),
        ));
    }
    Ok(Some(val))
}

pub fn parse_cpu_limit(raw: &str) -> AppResult<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    let val: f64 = trimmed.parse().map_err(|_| {
        AppError::Validation("CPU limit must be a decimal number of cores (e.g., 0.5 or 1.5)".into())
    })?;
    if !(0.1..=32.0).contains(&val) {
        return Err(AppError::Validation(
            "CPU limit must be between 0.1 and 32.0 cores".into(),
        ));
    }
    Ok(format!("{:.2}", val).trim_end_matches('0').trim_end_matches('.').to_string())
}

/// Parses bulk `.env` text into `(key, value)` pairs, ignoring comments and blank lines.
pub fn parse_bulk_env(raw: &str) -> AppResult<Vec<(String, String)>> {
    let mut pairs = Vec::new();
    for (idx, raw_line) in raw.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").map(str::trim).unwrap_or(line);
        let Some((k, v)) = line.split_once('=') else {
            return Err(AppError::Validation(format!(
                "Line {} is not a valid KEY=VALUE pair",
                idx + 1
            )));
        };
        let key = k.trim();
        validate_env_key(key)?;
        let val = unquote_env_value(v.trim());
        pairs.push((key.to_string(), val));
    }
    Ok(pairs)
}

fn unquote_env_value(val: &str) -> String {
    if val.len() >= 2
        && ((val.starts_with('"') && val.ends_with('"'))
            || (val.starts_with('\'') && val.ends_with('\'')))
    {
        val[1..val.len() - 1].to_string()
    } else {
        val.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_slug_validation() {
        assert!(validate_slug("kitarai").is_ok());
        assert!(validate_slug("my-app-2").is_ok());
        assert!(validate_slug("a").is_ok());

        assert!(validate_slug("").is_err());
        assert!(validate_slug("-leading").is_err());
        assert!(validate_slug("trailing-").is_err());
        assert!(validate_slug("../etc/passwd").is_err());
        assert!(validate_slug("UpperCase").is_err());
        assert!(validate_slug("has_underscore").is_err());
        assert!(validate_slug("has space").is_err());
    }

    #[test]
    fn test_subdomain_validation() {
        assert!(validate_subdomain("").is_ok());
        assert!(validate_subdomain("@").is_ok());
        assert!(validate_subdomain("app").is_ok());
        assert!(validate_subdomain("ws-1").is_ok());
        assert!(validate_subdomain("api2").is_ok());

        assert_eq!(format_route_fqdn("", "amirdevs.org"), "amirdevs.org");
        assert_eq!(format_route_fqdn("@", "amirdevs.org"), "amirdevs.org");
        assert_eq!(format_route_fqdn("app", "amirdevs.org"), "app.amirdevs.org");

        assert!(validate_subdomain("app.evil").is_err());
        assert!(validate_subdomain("app`) || Host(`pwn").is_err());
        assert!(validate_subdomain("-leading").is_err());
    }

    #[test]
    fn test_bulk_env_parsing() {
        let raw = r#"
        # Comment line
        APP_NAME="KitarAI"
        export APP_ENV=production
        EMPTY_VAL=
        QUOTED_SINGLE='hello world'
        "#;
        let parsed = parse_bulk_env(raw).unwrap();
        assert_eq!(
            parsed,
            vec![
                ("APP_NAME".into(), "KitarAI".into()),
                ("APP_ENV".into(), "production".into()),
                ("EMPTY_VAL".into(), "".into()),
                ("QUOTED_SINGLE".into(), "hello world".into()),
            ]
        );
    }
}
