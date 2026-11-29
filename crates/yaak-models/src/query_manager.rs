use crate::client_db::{ClientDb, WriteDb};
use crate::error::Error::GenericError;
use crate::util::ModelPayload;
use rusqlite::{Transaction, TransactionBehavior};
#[cfg(not(target_arch = "wasm32"))]
use std::cell::RefCell;
use std::sync::mpsc;
#[cfg(not(target_arch = "wasm32"))]
use yaak_database::PostgresPool;
use yaak_database::{ConnectionOrTx, DbContext, SqlitePool};

#[derive(Debug, Clone)]
enum QueryBackend {
    Sqlite {
        readers: SqlitePool,
        writer: SqlitePool,
    },
    #[cfg(not(target_arch = "wasm32"))]
    Postgres { pool: PostgresPool },
}

/// Reads come from a pool; writes go through either a dedicated single SQLite writer
/// or a PostgreSQL MVCC connection pool.
#[derive(Debug, Clone)]
pub struct QueryManager {
    backend: QueryBackend,
    events_tx: mpsc::Sender<ModelPayload>,
}

impl QueryManager {
    /// `writer` must be a pool with a single connection; see [`crate::init_standalone`].
    pub fn new(
        readers: SqlitePool,
        writer: SqlitePool,
        events_tx: mpsc::Sender<ModelPayload>,
    ) -> Self {
        QueryManager { backend: QueryBackend::Sqlite { readers, writer }, events_tx }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn new_postgres(pool: PostgresPool, events_tx: mpsc::Sender<ModelPayload>) -> Self {
        QueryManager { backend: QueryBackend::Postgres { pool }, events_tx }
    }

    pub fn is_postgres(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            matches!(self.backend, QueryBackend::Postgres { .. })
        }
        #[cfg(target_arch = "wasm32")]
        {
            false
        }
    }

    /// A read handle from the reader pool.
    pub fn connect(&self) -> ClientDb<'_> {
        match &self.backend {
            QueryBackend::Sqlite { readers, .. } => {
                let conn =
                    readers.get().expect("Failed to get a new SQLite DB connection from the pool");
                ClientDb::new(DbContext::new(ConnectionOrTx::Connection(conn)))
            }
            #[cfg(not(target_arch = "wasm32"))]
            QueryBackend::Postgres { pool } => {
                let conn =
                    pool.get().expect("Failed to get a new PostgreSQL DB connection from the pool");
                ClientDb::new(DbContext::new(ConnectionOrTx::PostgresConnection(RefCell::new(
                    conn,
                ))))
            }
        }
    }

    /// Run `func` in a transaction.
    ///
    /// Model events for the writes are sent once the transaction commits.
    pub fn with_tx<T, E>(
        &self,
        func: impl FnOnce(&WriteDb) -> std::result::Result<T, E>,
    ) -> std::result::Result<T, E>
    where
        E: From<crate::error::Error>,
    {
        match &self.backend {
            QueryBackend::Sqlite { writer, .. } => {
                let conn = writer.get().map_err(crate::error::Error::SqlPoolError)?;
                let tx = Transaction::new_unchecked(&conn, TransactionBehavior::Immediate)
                    .map_err(crate::error::Error::SqlError)?;

                let db = WriteDb::new(DbContext::new(ConnectionOrTx::Transaction(&tx)));

                match func(&db) {
                    Ok(val) => {
                        let events = db.into_events();
                        tx.commit().map_err(|e| {
                            GenericError(format!("Failed to commit transaction {e:?}"))
                        })?;
                        for payload in events {
                            let _ = self.events_tx.send(payload);
                        }
                        Ok(val)
                    }
                    Err(e) => {
                        drop(db);
                        tx.rollback().map_err(|e| {
                            GenericError(format!("Failed to rollback transaction {e:?}"))
                        })?;
                        Err(e)
                    }
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            QueryBackend::Postgres { pool } => {
                let mut conn = pool.get().map_err(crate::error::Error::SqlPoolError)?;
                let tx = conn.transaction().map_err(crate::error::Error::PostgresError)?;
                let tx_cell = RefCell::new(tx);
                let result = {
                    let db =
                        WriteDb::new(DbContext::new(ConnectionOrTx::PostgresTransaction(&tx_cell)));
                    match func(&db) {
                        Ok(val) => Ok((val, db.into_events())),
                        Err(e) => Err(e),
                    }
                };

                match result {
                    Ok((val, events)) => {
                        let tx = tx_cell.into_inner();
                        tx.commit().map_err(|e| {
                            GenericError(format!("Failed to commit transaction {e:?}"))
                        })?;
                        for payload in events {
                            let _ = self.events_tx.send(payload);
                        }
                        Ok(val)
                    }
                    Err(e) => {
                        let tx = tx_cell.into_inner();
                        tx.rollback().map_err(|e| {
                            GenericError(format!("Failed to rollback transaction {e:?}"))
                        })?;
                        Err(e)
                    }
                }
            }
        }
    }
}
