pub mod connection_or_tx;
pub mod db_context;
#[cfg(all(feature = "sqlcipher", not(target_arch = "wasm32")))]
pub mod encryption;
pub mod error;
pub mod migrate;
#[cfg(not(target_arch = "wasm32"))]
pub mod pg;
pub mod pool;
pub mod row;
pub mod traits;
pub mod update_source;
pub mod util;

// Re-export key types for convenience
pub use connection_or_tx::ConnectionOrTx;
#[cfg(not(target_arch = "wasm32"))]
pub use connection_or_tx::PgExec;
pub use db_context::DbContext;
pub use error::{Error, Result};
pub use migrate::run_migrations;
#[cfg(not(target_arch = "wasm32"))]
pub use pg::{PgValue, build_postgres};
pub use pool::{PoolError, SqliteConn, SqlitePool};
#[cfg(not(target_arch = "wasm32"))]
pub use pool::{PostgresConn, PostgresPool, PostgresTransaction, run_off_tokio};
pub use row::{DbColumnIndex, DbRow, FromDbValue};
pub use traits::{UpsertModelInfo, upsert_date};
pub use update_source::{ModelChangeEvent, UpdateSource};
pub use util::{generate_id, generate_id_of_length, generate_prefixed_id};

// Re-export types that consumers will need
#[cfg(not(target_arch = "wasm32"))]
pub use postgres;
#[cfg(not(target_arch = "wasm32"))]
pub use r2d2;
#[cfg(not(target_arch = "wasm32"))]
pub use r2d2_postgres;
#[cfg(not(target_arch = "wasm32"))]
pub use r2d2_sqlite;
pub use rusqlite;
pub use sea_query;
