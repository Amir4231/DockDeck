use std::path::Path;

use anyhow::{Result, bail};
use chrono::Utc;
use rand::Rng;
use sqlx::SqlitePool;
use tokio::fs;

use crate::error::{AppError, AppResult};
use crate::models::{ManagedDatabase, ManagedDatabaseView};
use crate::services::activity::record_activity;
use crate::services::crypto::CryptoService;
use crate::services::docker::DockerService;
use crate::services::validation::validate_slug;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DbEngine {
    Postgresql,
    Mariadb,
    Mysql,
    Mongodb,
    Redis,
    Sqlite,
}

impl DbEngine {
    pub fn from_str(s: &str) -> AppResult<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "postgresql" | "postgres" => Ok(Self::Postgresql),
            "mariadb" => Ok(Self::Mariadb),
            "mysql" => Ok(Self::Mysql),
            "mongodb" | "mongo" => Ok(Self::Mongodb),
            "redis" => Ok(Self::Redis),
            "sqlite" => Ok(Self::Sqlite),
            other => Err(AppError::Validation(format!(
                "Unsupported database engine '{}'",
                other
            ))),
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Postgresql => "postgresql",
            Self::Mariadb => "mariadb",
            Self::Mysql => "mysql",
            Self::Mongodb => "mongodb",
            Self::Redis => "redis",
            Self::Sqlite => "sqlite",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Postgresql => "PostgreSQL 16",
            Self::Mariadb => "MariaDB 11.4",
            Self::Mysql => "MySQL 8.4",
            Self::Mongodb => "MongoDB 7",
            Self::Redis => "Redis 7.2",
            Self::Sqlite => "SQLite File",
        }
    }

    pub fn image(self) -> &'static str {
        match self {
            Self::Postgresql => "postgres:16-alpine",
            Self::Mariadb => "mariadb:11.4",
            Self::Mysql => "mysql:8.4",
            Self::Mongodb => "mongo:7.0",
            Self::Redis => "redis:7.2-alpine",
            Self::Sqlite => "",
        }
    }

    pub fn default_port(self) -> i64 {
        match self {
            Self::Postgresql => 5432,
            Self::Mariadb | Self::Mysql => 3306,
            Self::Mongodb => 27017,
            Self::Redis => 6379,
            Self::Sqlite => 0,
        }
    }

    pub fn default_env_key(self) -> &'static str {
        match self {
            Self::Redis => "REDIS_URL",
            _ => "DATABASE_URL",
        }
    }
}

pub fn generate_secure_password(len: usize) -> String {
    const CHARSET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789";
    let mut rng = rand::rng();
    (0..len.max(16))
        .map(|_| {
            let idx = rng.random_range(0..CHARSET.len());
            CHARSET[idx] as char
        })
        .collect()
}

pub fn validate_db_identifier(val: &str, label: &str) -> AppResult<()> {
    if val.is_empty()
        || val.len() > 48
        || !val
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err(AppError::Validation(format!(
            "{} must contain only alphanumeric characters and underscores (1-48 chars)",
            label
        )));
    }
    Ok(())
}

pub fn generate_database_compose(
    db: &ManagedDatabase,
    password: &str,
    proxy_network: &str,
) -> Result<String> {
    let engine = DbEngine::from_str(&db.engine).map_err(|e| anyhow::anyhow!(e.to_string()))?;
    if engine == DbEngine::Sqlite {
        bail!("SQLite is file-based and does not use a Docker compose file");
    }

    let net = if proxy_network.trim().is_empty() {
        "proxy"
    } else {
        proxy_network.trim()
    };

    let mut env_lines = String::new();
    let mut command_line = String::new();
    let volume_target = match engine {
        DbEngine::Postgresql => {
            env_lines.push_str(&format!(
                "      POSTGRES_DB: \"{}\"\n      POSTGRES_USER: \"{}\"\n      POSTGRES_PASSWORD: \"{}\"\n",
                db.db_name, db.db_user, password
            ));
            "/var/lib/postgresql/data"
        }
        DbEngine::Mariadb => {
            env_lines.push_str(&format!(
                "      MARIADB_DATABASE: \"{}\"\n      MARIADB_USER: \"{}\"\n      MARIADB_PASSWORD: \"{}\"\n      MARIADB_ROOT_PASSWORD: \"{}\"\n",
                db.db_name, db.db_user, password, password
            ));
            "/var/lib/mysql"
        }
        DbEngine::Mysql => {
            env_lines.push_str(&format!(
                "      MYSQL_DATABASE: \"{}\"\n      MYSQL_USER: \"{}\"\n      MYSQL_PASSWORD: \"{}\"\n      MYSQL_ROOT_PASSWORD: \"{}\"\n",
                db.db_name, db.db_user, password, password
            ));
            "/var/lib/mysql"
        }
        DbEngine::Mongodb => {
            env_lines.push_str(&format!(
                "      MONGO_INITDB_ROOT_USERNAME: \"{}\"\n      MONGO_INITDB_ROOT_PASSWORD: \"{}\"\n      MONGO_INITDB_DATABASE: \"{}\"\n",
                db.db_user, password, db.db_name
            ));
            "/data/db"
        }
        DbEngine::Redis => {
            command_line = format!(
                "    command: [\"redis-server\", \"--save\", \"60\", \"1\", \"--requirepass\", \"{}\"]\n",
                password
            );
            "/data"
        }
        DbEngine::Sqlite => unreachable!(),
    };

    let ports_block = if let Some(hp) = db.host_port {
        format!(
            "    ports:\n      - \"127.0.0.1:{}:{}\"\n",
            hp, db.internal_port
        )
    } else {
        String::new()
    };

    let env_block = if env_lines.is_empty() {
        String::new()
    } else {
        format!("    environment:\n{}", env_lines)
    };

    Ok(format!(
        "# Managed by DockDeck — Isolated Database Container\nservices:\n  db:\n    image: {image}\n    container_name: {ctr}\n    restart: unless-stopped\n    mem_limit: {mem}m\n{command_line}{env_block}{ports_block}    volumes:\n      - ./data:{volume_target}\n    networks:\n      - {net}\n    labels:\n      - \"dockdeck.database={slug}\"\n\nnetworks:\n  {net}:\n    external: true\n",
        image = engine.image(),
        ctr = db.container_name,
        mem = db.memory_limit_mb.max(128),
        slug = db.slug,
        net = net,
    ))
}

pub fn connection_strings(
    db: &ManagedDatabase,
    password: &str,
    external_host: &str,
) -> (String, Option<String>) {
    let engine = DbEngine::from_str(&db.engine).unwrap_or(DbEngine::Postgresql);
    let internal = build_uri(
        engine,
        &db.container_name,
        db.internal_port,
        &db.db_user,
        password,
        &db.db_name,
        &db.slug,
    );
    let external = db.host_port.map(|hp| {
        let host = if external_host.trim().is_empty() {
            "127.0.0.1"
        } else {
            external_host.trim()
        };
        build_uri(
            engine,
            host,
            hp,
            &db.db_user,
            password,
            &db.db_name,
            &db.slug,
        )
    });
    (internal, external)
}

fn build_uri(
    engine: DbEngine,
    host: &str,
    port: i64,
    user: &str,
    password: &str,
    db_name: &str,
    slug: &str,
) -> String {
    match engine {
        DbEngine::Postgresql => {
            format!("postgresql://{}:{}@{}:{}/{}", user, password, host, port, db_name)
        }
        DbEngine::Mariadb | DbEngine::Mysql => {
            format!("mysql://{}:{}@{}:{}/{}", user, password, host, port, db_name)
        }
        DbEngine::Mongodb => format!(
            "mongodb://{}:{}@{}:{}/{}?authSource=admin",
            user, password, host, port, db_name
        ),
        DbEngine::Redis => format!("redis://:{}@{}:{}", password, host, port),
        DbEngine::Sqlite => format!("file:/srv/apps/_databases/{}/{}.db", slug, db_name),
    }
}

pub fn db_dir(apps_dir: &Path, slug: &str) -> std::path::PathBuf {
    apps_dir.join("_databases").join(slug)
}

pub fn to_database_view(db: ManagedDatabase, live_running: bool) -> ManagedDatabaseView {
    let engine = DbEngine::from_str(&db.engine).unwrap_or(DbEngine::Postgresql);
    let (status_label, status_class) = if engine == DbEngine::Sqlite {
        ("Ready", "ledger-tag-emerald")
    } else if live_running {
        ("Online", "ledger-tag-emerald")
    } else if db.status == "error" {
        ("Error", "ledger-tag-crimson")
    } else {
        ("Stopped", "ledger-tag-slate")
    };

    ManagedDatabaseView {
        id: db.id,
        name: db.name,
        slug: db.slug,
        engine: db.engine,
        engine_label: engine.label().to_string(),
        version: db.version,
        container_name: db.container_name,
        db_name: db.db_name,
        db_user: db.db_user,
        internal_port: db.internal_port,
        host_port: db.host_port,
        memory_limit_mb: db.memory_limit_mb,
        status: db.status,
        status_label: status_label.to_string(),
        status_class: status_class.to_string(),
        live_running: if engine == DbEngine::Sqlite {
            true
        } else {
            live_running
        },
        default_env_key: engine.default_env_key().to_string(),
        created_at: db.created_at,
    }
}

pub async fn provision_database(
    pool: &SqlitePool,
    crypto: &CryptoService,
    docker: &DockerService,
    apps_dir: &Path,
    proxy_network: &str,
    name: &str,
    slug: &str,
    engine: DbEngine,
    db_name: &str,
    db_user: &str,
    host_port: Option<i64>,
    memory_limit_mb: i64,
) -> AppResult<ManagedDatabase> {
    validate_slug(slug)?;
    validate_db_identifier(db_name, "Database name")?;
    validate_db_identifier(db_user, "Database user")?;
    if let Some(hp) = host_port {
        if !(1024..=65535).contains(&hp) {
            return Err(AppError::Validation(
                "Host port must be between 1024 and 65535".into(),
            ));
        }
    }

    let password = generate_secure_password(24);
    let password_enc = crypto.encrypt(&password)?;
    let container_name = format!("dockdeck-db-{}", slug);
    let now = Utc::now().to_rfc3339();
    let internal_port = engine.default_port();
    let mem = memory_limit_mb.clamp(128, 16384);

    let id = sqlx::query_scalar::<_, i64>(
        r#"
        INSERT INTO managed_databases (
            name, slug, engine, version, container_name, db_name, db_user,
            password_encrypted, internal_port, host_port, memory_limit_mb, status,
            created_at, updated_at
        )
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 'creating', ?12, ?12)
        RETURNING id
        "#,
    )
    .bind(name.trim())
    .bind(slug)
    .bind(engine.key())
    .bind("latest")
    .bind(&container_name)
    .bind(db_name)
    .bind(db_user)
    .bind(&password_enc)
    .bind(internal_port)
    .bind(host_port)
    .bind(mem)
    .bind(&now)
    .fetch_one(pool)
    .await
    .map_err(|e| {
        if e.to_string().contains("UNIQUE") {
            AppError::Conflict(format!("A database with slug '{}' already exists", slug))
        } else {
            AppError::Database(e)
        }
    })?;

    let db_row = sqlx::query_as::<_, ManagedDatabase>(
        "SELECT id, name, slug, engine, version, container_name, db_name, db_user, password_encrypted, internal_port, host_port, memory_limit_mb, status, created_at, updated_at FROM managed_databases WHERE id = ?1",
    )
    .bind(id)
    .fetch_one(pool)
    .await?;

    let dir = db_dir(apps_dir, slug);
    fs::create_dir_all(dir.join("data"))
        .await
        .map_err(|e| AppError::Internal(anyhow::anyhow!("Failed to create DB dir: {}", e)))?;

    if engine == DbEngine::Sqlite {
        let sqlite_file = dir.join(format!("{}.db", db_name));
        if !sqlite_file.exists() {
            let _ = fs::write(&sqlite_file, b"").await;
        }
        sqlx::query("UPDATE managed_databases SET status = 'online', updated_at = ?1 WHERE id = ?2")
            .bind(Utc::now().to_rfc3339())
            .bind(id)
            .execute(pool)
            .await?;
    } else {
        let compose_yaml = generate_database_compose(&db_row, &password, proxy_network)?;
        fs::write(dir.join("compose.yml"), compose_yaml.as_bytes())
            .await
            .map_err(|e| AppError::Internal(anyhow::anyhow!("Failed to write DB compose.yml: {}", e)))?;

        let compose_slug = format!("db-{}", slug);
        let (ok, out) = docker
            .run_compose(&dir, &compose_slug, &["up", "-d"])
            .await?;
        let new_status = if ok { "online" } else { "error" };
        sqlx::query("UPDATE managed_databases SET status = ?1, updated_at = ?2 WHERE id = ?3")
            .bind(new_status)
            .bind(Utc::now().to_rfc3339())
            .bind(id)
            .execute(pool)
            .await?;

        if !ok {
            record_activity(
                pool,
                slug,
                "db_provision_failed",
                "panel",
                &format!("Database '{}' ({}) failed to start: {}", name, engine.label(), out.trim()),
                "error",
            )
            .await;
            return Err(AppError::Internal(anyhow::anyhow!(
                "Failed to start {} container: {}",
                engine.label(),
                out.trim()
            )));
        }
    }

    record_activity(
        pool,
        slug,
        "db_create",
        "panel",
        &format!("Provisioned {} database '{}'", engine.label(), name),
        "ok",
    )
    .await;

    let updated = sqlx::query_as::<_, ManagedDatabase>(
        "SELECT id, name, slug, engine, version, container_name, db_name, db_user, password_encrypted, internal_port, host_port, memory_limit_mb, status, created_at, updated_at FROM managed_databases WHERE id = ?1",
    )
    .bind(id)
    .fetch_one(pool)
    .await?;

    Ok(updated)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_password_generation_and_uris() {
        let p1 = generate_secure_password(24);
        let p2 = generate_secure_password(24);
        assert_eq!(p1.len(), 24);
        assert_ne!(p1, p2);
        assert!(p1.chars().all(|c| c.is_ascii_alphanumeric()));

        let db = ManagedDatabase {
            id: 1,
            name: "Main Postgres".into(),
            slug: "main-pg".into(),
            engine: "postgresql".into(),
            version: "16".into(),
            container_name: "dockdeck-db-main-pg".into(),
            db_name: "app_db".into(),
            db_user: "app_user".into(),
            password_encrypted: vec![],
            internal_port: 5432,
            host_port: Some(54320),
            memory_limit_mb: 512,
            status: "online".into(),
            created_at: "".into(),
            updated_at: "".into(),
        };

        let (internal, external) = connection_strings(&db, "SecretPass123", "100.64.0.10");
        assert_eq!(internal, "postgresql://app_user:SecretPass123@dockdeck-db-main-pg:5432/app_db");
        assert_eq!(external.unwrap(), "postgresql://app_user:SecretPass123@100.64.0.10:54320/app_db");

        let compose = generate_database_compose(&db, "SecretPass123", "proxy").unwrap();
        assert!(compose.contains("postgres:16-alpine"));
        assert!(compose.contains("container_name: dockdeck-db-main-pg"));
        assert!(compose.contains("127.0.0.1:54320:5432"));
        assert!(compose.contains("external: true"));
    }
}
