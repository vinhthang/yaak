use serde::Deserialize;
use std::path::{Path, PathBuf};
use yaak_models::PostgresConfig;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct YaakCliConfig {
    pub database: DatabaseTomlConfig,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct DatabaseTomlConfig {
    pub backend: Option<String>,
    pub url: Option<String>,
    pub max_connections: Option<u32>,
    pub min_idle: Option<u32>,
    pub connect_timeout_secs: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DatabaseConfigSource {
    CliFlag,
    EnvVar,
    ConfigFile(PathBuf),
    DataDirToml(PathBuf),
    DefaultSqlite,
}

impl DatabaseConfigSource {
    pub fn label(&self) -> String {
        match self {
            Self::CliFlag => "--database-url".to_string(),
            Self::EnvVar => "YAAK_DATABASE_URL".to_string(),
            Self::ConfigFile(path) => format!("--config ({})", path.display()),
            Self::DataDirToml(path) => format!("yaak.toml ({})", path.display()),
            Self::DefaultSqlite => "default (sqlite)".to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub enum ResolvedDatabaseBackend {
    Sqlite {
        db_path: PathBuf,
        blob_path: PathBuf,
    },
    Postgres(PostgresConfig),
}

#[derive(Debug, Clone)]
pub struct ResolvedDatabaseConfig {
    pub backend: ResolvedDatabaseBackend,
    pub source: DatabaseConfigSource,
}

impl ResolvedDatabaseConfig {
    pub fn backend_name(&self) -> &'static str {
        match &self.backend {
            ResolvedDatabaseBackend::Sqlite { .. } => "sqlite",
            ResolvedDatabaseBackend::Postgres(_) => "postgres",
        }
    }

    pub fn config_source_label(&self) -> String {
        self.source.label()
    }

    pub fn redacted_target(&self) -> String {
        match &self.backend {
            ResolvedDatabaseBackend::Sqlite { db_path, .. } => db_path.display().to_string(),
            ResolvedDatabaseBackend::Postgres(pg) => redact_database_url(&pg.url),
        }
    }
}

#[derive(Debug, Clone)]
pub struct DatabaseResolutionInput<'a> {
    pub data_dir: &'a Path,
    pub cli_database_url: Option<&'a str>,
    pub env_database_url: Option<&'a str>,
    pub cli_config_path: Option<&'a Path>,
}

/// Resolve the database backend configuration using precedence:
/// `--database-url` > `YAAK_DATABASE_URL` > `--config` > `<data_dir>/yaak.toml` > default SQLite.
pub fn resolve_database_config(
    input: &DatabaseResolutionInput<'_>,
) -> Result<ResolvedDatabaseConfig, String> {
    resolve_database_config_with_env(input, &|k| std::env::var(k).ok())
}

pub fn resolve_database_config_with_env(
    input: &DatabaseResolutionInput<'_>,
    env_lookup: &impl Fn(&str) -> Option<String>,
) -> Result<ResolvedDatabaseConfig, String> {
    let default_db_path = input.data_dir.join("db.sqlite");
    let default_blob_path = input.data_dir.join("blobs.sqlite");

    let (toml_cfg, toml_source): (Option<YaakCliConfig>, Option<DatabaseConfigSource>) =
        if let Some(config_path) = input.cli_config_path {
            let content = std::fs::read_to_string(config_path).map_err(|e| {
                format!("Failed to read config file {}: {e}", config_path.display())
            })?;
            let parsed: YaakCliConfig = toml::from_str(&content).map_err(|e| {
                format!("Failed to parse TOML config {}: {e}", config_path.display())
            })?;
            (Some(parsed), Some(DatabaseConfigSource::ConfigFile(config_path.to_path_buf())))
        } else {
            let candidate = input.data_dir.join("yaak.toml");
            if candidate.exists() {
                let content = std::fs::read_to_string(&candidate).map_err(|e| {
                    format!("Failed to read config file {}: {e}", candidate.display())
                })?;
                let parsed: YaakCliConfig = toml::from_str(&content).map_err(|e| {
                    format!("Failed to parse TOML config {}: {e}", candidate.display())
                })?;
                (Some(parsed), Some(DatabaseConfigSource::DataDirToml(candidate)))
            } else {
                (None, None)
            }
        };

    let (raw_url, source, from_explicit_override) = if let Some(cli_url) =
        input.cli_database_url.map(str::trim).filter(|s| !s.is_empty())
    {
        (Some(cli_url.to_string()), DatabaseConfigSource::CliFlag, true)
    } else if let Some(env_url) = input.env_database_url.map(str::trim).filter(|s| !s.is_empty()) {
        (Some(env_url.to_string()), DatabaseConfigSource::EnvVar, true)
    } else if let (Some(cfg), Some(src)) = (&toml_cfg, toml_source) {
        let backend_choice =
            cfg.database.backend.as_deref().map(str::trim).map(str::to_ascii_lowercase);
        match backend_choice.as_deref() {
            Some("sqlite") => {
                return Ok(ResolvedDatabaseConfig {
                    backend: ResolvedDatabaseBackend::Sqlite {
                        db_path: default_db_path,
                        blob_path: default_blob_path,
                    },
                    source: src,
                });
            }
            Some("postgres") | Some("postgresql") => {
                let url = cfg.database.url.as_deref().map(str::trim).filter(|s| !s.is_empty());
                let Some(url) = url else {
                    return Err(format!(
                        "{}: database.backend = \"postgres\" requires database.url to be set",
                        src.label()
                    ));
                };
                (Some(url.to_string()), src, false)
            }
            Some(other) => {
                return Err(format!(
                    "{}: unsupported database.backend \"{other}\" (expected \"sqlite\" or \"postgres\")",
                    src.label()
                ));
            }
            None => {
                if let Some(url) =
                    cfg.database.url.as_deref().map(str::trim).filter(|s| !s.is_empty())
                {
                    (Some(url.to_string()), src, false)
                } else {
                    (None, src, false)
                }
            }
        }
    } else {
        (None, DatabaseConfigSource::DefaultSqlite, false)
    };

    let Some(raw_url) = raw_url else {
        return Ok(ResolvedDatabaseConfig {
            backend: ResolvedDatabaseBackend::Sqlite {
                db_path: default_db_path,
                blob_path: default_blob_path,
            },
            source,
        });
    };

    let expanded_url = expand_env_vars(&raw_url, env_lookup)?;
    if !is_postgres_url(&expanded_url) {
        let origin = if from_explicit_override {
            source.label()
        } else {
            format!("{} database.url", source.label())
        };
        return Err(format!(
            "{origin} must start with postgres:// or postgresql:// (got {})",
            redact_database_url(&expanded_url)
        ));
    }

    let mut pg = PostgresConfig::new(expanded_url);
    if let Some(cfg) = toml_cfg {
        if let Some(max) = cfg.database.max_connections {
            if max == 0 {
                return Err("database.max_connections must be >= 1".to_string());
            }
            pg.max_connections = max;
        }
        if let Some(min_idle) = cfg.database.min_idle {
            pg.min_idle = min_idle;
        }
        if let Some(timeout) = cfg.database.connect_timeout_secs {
            if timeout == 0 {
                return Err("database.connect_timeout_secs must be >= 1".to_string());
            }
            pg.connect_timeout_secs = timeout;
        }
        if pg.min_idle > pg.max_connections {
            return Err(format!(
                "database.min_idle ({}) cannot exceed database.max_connections ({})",
                pg.min_idle, pg.max_connections
            ));
        }
    }

    Ok(ResolvedDatabaseConfig { backend: ResolvedDatabaseBackend::Postgres(pg), source })
}

pub fn is_postgres_url(url: &str) -> bool {
    let trimmed = url.trim();
    trimmed.starts_with("postgres://") || trimmed.starts_with("postgresql://")
}

/// Expand `${VAR_NAME}` placeholders using `env_lookup`. Fails fast if a referenced variable is
/// unset or empty, or if a `${` expression is malformed.
pub fn expand_env_vars(
    input: &str,
    env_lookup: &impl Fn(&str) -> Option<String>,
) -> Result<String, String> {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(idx) = rest.find("${") {
        out.push_str(&rest[..idx]);
        let after_open = &rest[idx + 2..];
        let Some(close_idx) = after_open.find('}') else {
            return Err("Malformed environment placeholder: missing closing '}'".to_string());
        };
        let var_name = after_open[..close_idx].trim();
        if var_name.is_empty() {
            return Err("Malformed environment placeholder: empty variable name ${}".to_string());
        }
        let val = env_lookup(var_name).filter(|v| !v.is_empty()).ok_or_else(|| {
            format!("Environment variable '{var_name}' referenced in database config is not set or empty")
        })?;
        out.push_str(&val);
        rest = &after_open[close_idx + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// Redact credentials from a database URL so passwords never leak in CLI output or MCP status.
pub fn redact_database_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Ok(mut parsed) = url::Url::parse(trimmed) {
        if parsed.password().is_some() {
            let _ = parsed.set_password(Some("***"));
        }
        return parsed.to_string();
    }
    if let Some(scheme_end) = trimmed.find("://") {
        let prefix = &trimmed[..scheme_end + 3];
        let rest = &trimmed[scheme_end + 3..];
        if let Some(at_idx) = rest.rfind('@') {
            let auth = &rest[..at_idx];
            let host = &rest[at_idx + 1..];
            if let Some(colon_idx) = auth.find(':') {
                let user = &auth[..colon_idx];
                return format!("{prefix}{user}:***@{host}");
            }
        }
    }
    trimmed.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use tempfile::TempDir;

    fn env_map<'a>(pairs: &[(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        let map: HashMap<&'a str, &'a str> = pairs.iter().copied().collect();
        move |k| map.get(k).map(|v| (*v).to_string())
    }

    #[test]
    fn precedence_prefers_cli_flag_then_env_then_config_then_data_dir_then_default() {
        let dir = TempDir::new().unwrap();
        let data_toml = dir.path().join("yaak.toml");
        std::fs::write(
            &data_toml,
            r#"
[database]
backend = "postgres"
url = "postgres://yaak:${POSTGRES_PASSWORD}@db-data:5432/yaak"
max_connections = 24
min_idle = 4
"#,
        )
        .unwrap();

        let explicit_cfg = dir.path().join("custom.toml");
        std::fs::write(
            &explicit_cfg,
            r#"
[database]
backend = "postgres"
url = "postgres://yaak:${CUSTOM_PW}@db-explicit:5432/yaak"
max_connections = 12
"#,
        )
        .unwrap();

        let lookup = env_map(&[("POSTGRES_PASSWORD", "secret1"), ("CUSTOM_PW", "secret2")]);

        // 1. CLI flag wins over everything
        let r = resolve_database_config_with_env(
            &DatabaseResolutionInput {
                data_dir: dir.path(),
                cli_database_url: Some("postgres://cli:pw@cli-host:5432/db"),
                env_database_url: Some("postgres://env:pw@env-host:5432/db"),
                cli_config_path: Some(&explicit_cfg),
            },
            &lookup,
        )
        .unwrap();
        assert_eq!(r.source, DatabaseConfigSource::CliFlag);
        match &r.backend {
            ResolvedDatabaseBackend::Postgres(pg) => {
                assert_eq!(pg.url, "postgres://cli:pw@cli-host:5432/db");
                assert_eq!(pg.max_connections, 12);
            }
            _ => panic!("expected postgres"),
        }

        // 2. Env var wins over --config and yaak.toml
        let r = resolve_database_config_with_env(
            &DatabaseResolutionInput {
                data_dir: dir.path(),
                cli_database_url: None,
                env_database_url: Some("postgres://env:pw@env-host:5432/db"),
                cli_config_path: Some(&explicit_cfg),
            },
            &lookup,
        )
        .unwrap();
        assert_eq!(r.source, DatabaseConfigSource::EnvVar);

        // 3. --config wins over <data_dir>/yaak.toml
        let r = resolve_database_config_with_env(
            &DatabaseResolutionInput {
                data_dir: dir.path(),
                cli_database_url: None,
                env_database_url: None,
                cli_config_path: Some(&explicit_cfg),
            },
            &lookup,
        )
        .unwrap();
        assert_eq!(r.source, DatabaseConfigSource::ConfigFile(explicit_cfg.clone()));
        match &r.backend {
            ResolvedDatabaseBackend::Postgres(pg) => {
                assert_eq!(pg.url, "postgres://yaak:secret2@db-explicit:5432/yaak");
                assert_eq!(pg.max_connections, 12);
            }
            _ => panic!("expected postgres"),
        }

        // 4. <data_dir>/yaak.toml used when no overrides given
        let r = resolve_database_config_with_env(
            &DatabaseResolutionInput {
                data_dir: dir.path(),
                cli_database_url: None,
                env_database_url: None,
                cli_config_path: None,
            },
            &lookup,
        )
        .unwrap();
        assert_eq!(r.source, DatabaseConfigSource::DataDirToml(data_toml));
        match &r.backend {
            ResolvedDatabaseBackend::Postgres(pg) => {
                assert_eq!(pg.url, "postgres://yaak:secret1@db-data:5432/yaak");
                assert_eq!(pg.max_connections, 24);
                assert_eq!(pg.min_idle, 4);
            }
            _ => panic!("expected postgres"),
        }

        // 5. Empty dir falls back to default sqlite
        let empty = TempDir::new().unwrap();
        let r = resolve_database_config_with_env(
            &DatabaseResolutionInput {
                data_dir: empty.path(),
                cli_database_url: None,
                env_database_url: None,
                cli_config_path: None,
            },
            &lookup,
        )
        .unwrap();
        assert_eq!(r.source, DatabaseConfigSource::DefaultSqlite);
        assert_eq!(r.backend_name(), "sqlite");
    }

    #[test]
    fn env_expansion_fails_fast_on_missing_or_malformed_placeholder() {
        let lookup = env_map(&[("EMPTY", "")]);
        let err = expand_env_vars("postgres://yaak:${MISSING}@localhost/db", &lookup).unwrap_err();
        assert!(err.contains("MISSING"));
        let err = expand_env_vars("postgres://yaak:${EMPTY}@localhost/db", &lookup).unwrap_err();
        assert!(err.contains("EMPTY"));
        let err = expand_env_vars("postgres://yaak:${UNCLOSED", &lookup).unwrap_err();
        assert!(err.contains("closing '}'"));
    }

    #[test]
    fn redact_database_url_masks_passwords() {
        assert_eq!(
            redact_database_url("postgres://yaak:s3cr3t@yaak-postgres:5432/yaak?sslmode=disable"),
            "postgres://yaak:***@yaak-postgres:5432/yaak?sslmode=disable"
        );
        assert_eq!(
            redact_database_url("postgres://yaak@yaak-postgres:5432/yaak"),
            "postgres://yaak@yaak-postgres:5432/yaak"
        );
    }
}
