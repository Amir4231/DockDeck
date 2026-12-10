use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use chrono::{Duration as ChronoDuration, Utc};
use rand::RngCore;
use scrypt::Scrypt;
use scrypt::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;

use crate::services::crypto::CryptoService;
use crate::services::github::get_setting;

pub const SESSION_COOKIE_NAME: &str = "dockdeck_session";

#[derive(Clone)]
pub struct RateLimiter {
    attempts: Arc<Mutex<HashMap<String, Vec<Instant>>>>,
}

impl RateLimiter {
    pub fn new() -> Self {
        Self {
            attempts: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn check_and_record(&self, key: &str, max_attempts: usize, window: Duration) -> bool {
        let now = Instant::now();
        let mut guard = self.attempts.lock().expect("rate limiter mutex poisoned");
        let list = guard.entry(key.to_string()).or_default();
        list.retain(|t| now.duration_since(*t) < window);
        if list.len() >= max_attempts {
            return false;
        }
        list.push(now);
        true
    }
}

pub fn hash_password(password: &str) -> Result<String> {
    let mut salt_bytes = [0u8; 16];
    rand::rng().fill_bytes(&mut salt_bytes);
    let salt = SaltString::encode_b64(&salt_bytes)
        .map_err(|e| anyhow::anyhow!("Failed to encode scrypt salt: {}", e))?;
    let hash = Scrypt
        .hash_password(password.as_bytes(), &salt)
        .map_err(|e| anyhow::anyhow!("Failed to hash password: {}", e))?;
    Ok(hash.to_string())
}

pub fn verify_password(password: &str, stored_hash: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(stored_hash) else {
        return false;
    };
    Scrypt
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

pub async fn is_auth_enabled(pool: &SqlitePool, crypto: &CryptoService) -> bool {
    get_setting(pool, crypto, "auth_enabled")
        .await
        .ok()
        .flatten()
        .map(|v| v == "true")
        .unwrap_or(false)
}

pub async fn create_session(
    pool: &SqlitePool,
    username: &str,
    provider: &str,
) -> Result<String> {
    let mut raw = [0u8; 32];
    rand::rng().fill_bytes(&mut raw);
    let token = hex::encode(raw);
    let token_hash = hash_session_token(&token);
    let now = Utc::now();
    let expires_at = (now + ChronoDuration::days(14)).to_rfc3339();

    sqlx::query(
        r#"
        INSERT INTO auth_sessions (token_hash, username, provider, expires_at, created_at)
        VALUES (?1, ?2, ?3, ?4, ?5)
        "#,
    )
    .bind(&token_hash)
    .bind(username)
    .bind(provider)
    .bind(&expires_at)
    .bind(now.to_rfc3339())
    .execute(pool)
    .await
    .context("Failed to insert auth session")?;

    Ok(token)
}

pub async fn validate_session(pool: &SqlitePool, token: &str) -> Option<String> {
    if token.trim().is_empty() {
        return None;
    }
    let token_hash = hash_session_token(token.trim());
    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT username, expires_at FROM auth_sessions WHERE token_hash = ?1",
    )
    .bind(&token_hash)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();

    let (username, expires_at) = row?;
    if let Ok(exp) = chrono::DateTime::parse_from_rfc3339(&expires_at) {
        if exp < Utc::now() {
            let _ = sqlx::query("DELETE FROM auth_sessions WHERE token_hash = ?1")
                .bind(&token_hash)
                .execute(pool)
                .await;
            return None;
        }
    }
    Some(username)
}

pub async fn delete_session(pool: &SqlitePool, token: &str) {
    let token_hash = hash_session_token(token.trim());
    let _ = sqlx::query("DELETE FROM auth_sessions WHERE token_hash = ?1")
        .bind(&token_hash)
        .execute(pool)
        .await;
}

pub fn extract_session_cookie(cookie_header: Option<&str>) -> Option<String> {
    let header = cookie_header?;
    for part in header.split(';') {
        let trimmed = part.trim();
        if let Some((k, v)) = trimmed.split_once('=') {
            if k.trim() == SESSION_COOKIE_NAME {
                let val = v.trim();
                if !val.is_empty() {
                    return Some(val.to_string());
                }
            }
        }
    }
    None
}

fn hash_session_token(token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    hex::encode(hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_scrypt_hash_and_verify() {
        let hash = hash_password("ThinkPad-L490-Secret!").expect("hash");
        assert!(verify_password("ThinkPad-L490-Secret!", &hash));
        assert!(!verify_password("wrong-password", &hash));
    }

    #[test]
    fn test_rate_limiter_window() {
        let rl = RateLimiter::new();
        for _ in 0..5 {
            assert!(rl.check_and_record("100.64.0.1", 5, Duration::from_secs(300)));
        }
        assert!(!rl.check_and_record("100.64.0.1", 5, Duration::from_secs(300)));
        assert!(rl.check_and_record("100.64.0.2", 5, Duration::from_secs(300)));
    }
}
