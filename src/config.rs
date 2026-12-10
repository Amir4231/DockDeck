use std::env;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};

#[derive(Debug, Clone)]
pub struct AppConfig {
    pub bind_addr: String,
    pub database_url: String,
    pub apps_dir: PathBuf,
    pub master_key: [u8; 32],
    pub panel_tailscale_url: String,
    pub default_base_domain: String,
    pub github_client_id: Option<String>,
    pub github_client_secret: Option<String>,
    pub public_url: Option<String>,
}

impl AppConfig {
    pub fn from_env() -> Result<Self> {
        let _ = dotenvy::dotenv();

        let bind_addr = env::var("BIND_ADDR").unwrap_or_else(|_| "127.0.0.1:9000".to_string());
        let database_url =
            env::var("DATABASE_URL").unwrap_or_else(|_| "sqlite:dockdeck.db?mode=rwc".to_string());
        let apps_dir = PathBuf::from(
            env::var("APPS_DIR").unwrap_or_else(|_| "/srv/apps".to_string()),
        );
        let panel_tailscale_url = env::var("PANEL_TAILSCALE_URL")
            .unwrap_or_else(|_| format!("http://{}", bind_addr));
        let default_base_domain =
            env::var("DEFAULT_BASE_DOMAIN").unwrap_or_else(|_| "amirdevs.org".to_string());

        let github_client_id = env::var("GITHUB_CLIENT_ID")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let github_client_secret = env::var("GITHUB_CLIENT_SECRET")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let public_url = env::var("PUBLIC_URL")
            .ok()
            .map(|s| s.trim().trim_end_matches('/').to_string())
            .filter(|s| !s.is_empty());

        let master_key_raw = env::var("MASTER_KEY").context(
            "MASTER_KEY environment variable is required (64-char hex string or 32-byte base64)",
        )?;
        let master_key = parse_master_key(&master_key_raw)?;

        Ok(Self {
            bind_addr,
            database_url,
            apps_dir,
            master_key,
            panel_tailscale_url,
            default_base_domain,
            github_client_id,
            github_client_secret,
            public_url,
        })
    }
}

pub fn parse_master_key(raw: &str) -> Result<[u8; 32]> {
    let trimmed = raw.trim();
    if trimmed.len() == 64 {
        let bytes = hex::decode(trimmed).context("MASTER_KEY looks like hex but failed to decode")?;
        if bytes.len() == 32 {
            let mut key = [0u8; 32];
            key.copy_from_slice(&bytes);
            return Ok(key);
        }
    }

    use base64::Engine;
    if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(trimmed) {
        if bytes.len() == 32 {
            let mut key = [0u8; 32];
            key.copy_from_slice(&bytes);
            return Ok(key);
        }
    }

    bail!("MASTER_KEY must be a 64-character hex string (32 bytes) or 32-byte standard base64")
}
