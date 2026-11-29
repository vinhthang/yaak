//! Where connections come from.
//!
//! Every query in the model layer asks a pool for a connection, uses it, and
//! hands it back. That is the whole contract, and it is the one place the
//! desktop and the browser genuinely differ: the desktop has threads and wants
//! an r2d2 pool; a browser tab has one thread, no way to spawn another, and one
//! connection is exactly enough. Everything above this module is identical on
//! both.
//!
//! On native targets `SqlitePool` *is* `r2d2::Pool` — a type alias, so nothing
//! that already builds pools changes. On wasm it is one connection that every
//! `get()` hands out a shared handle to.
//!
//! A `SqliteConn` only ever derefs immutably. The code above this layer opens
//! transactions with [`rusqlite::Transaction::new_unchecked`], which takes
//! `&Connection`; the `&mut` that `Connection::transaction` demands is a
//! compile-time guard against nesting a transaction on one connection, and it
//! is what would have forced the wasm pool to lend its connection exclusively.
//! The model layer nests connections freely — a helper that already holds one
//! calls another that asks for its own — so an exclusive lend would panic on
//! the second ask. Sharing the handle instead makes nested *reads* work the way
//! they do on the desktop; nested *write transactions* fail on both, only
//! differently (here SQLite refuses the inner `BEGIN`; natively the inner
//! call waits for the one writer connection, which the outer call holds, and
//! times out).

#[cfg(not(target_arch = "wasm32"))]
mod imp {
    use postgres::types::ToSql;
    use postgres::{NoTls, Row};
    use r2d2_postgres::PostgresConnectionManager;
    use r2d2_sqlite::SqliteConnectionManager;
    use std::fmt;
    use std::sync::Arc;

    pub type SqlitePool = r2d2::Pool<SqliteConnectionManager>;
    pub type SqliteConn = r2d2::PooledConnection<SqliteConnectionManager>;
    pub type PoolError = r2d2::Error;

    /// Run a closure off any active Tokio runtime thread so synchronous `postgres` / `r2d2_postgres`
    /// calls and destructors never panic with `Cannot start a runtime from within a runtime`.
    pub fn run_off_tokio<'env, F, R>(f: F) -> R
    where
        F: FnOnce() -> R + Send + 'env,
        R: Send + 'env,
    {
        if tokio::runtime::Handle::try_current().is_ok() {
            std::thread::scope(|s| match s.spawn(f).join() {
                Ok(val) => val,
                Err(payload) => std::panic::resume_unwind(payload),
            })
        } else {
            f()
        }
    }

    #[derive(Debug)]
    struct PostgresPoolHolder(Option<r2d2::Pool<PostgresConnectionManager<NoTls>>>);

    impl Drop for PostgresPoolHolder {
        fn drop(&mut self) {
            let Some(pool) = self.0.take() else {
                return;
            };
            if tokio::runtime::Handle::try_current().is_ok() {
                let _ = std::thread::spawn(move || drop(pool)).join();
            } else {
                drop(pool);
            }
        }
    }

    #[derive(Clone, Debug)]
    pub struct PostgresPool(Arc<PostgresPoolHolder>);

    impl PostgresPool {
        pub fn build(
            builder: r2d2::Builder<PostgresConnectionManager<NoTls>>,
            manager: PostgresConnectionManager<NoTls>,
        ) -> std::result::Result<Self, PoolError> {
            let pool = run_off_tokio(move || builder.build(manager))?;
            Ok(Self(Arc::new(PostgresPoolHolder(Some(pool)))))
        }

        pub fn get(&self) -> std::result::Result<PostgresConn, PoolError> {
            let pool = self.0.0.as_ref().expect("PostgresPool already dropped");
            let conn = run_off_tokio(|| pool.get())?;
            Ok(PostgresConn(Some(conn)))
        }
    }

    pub struct PostgresConn(Option<r2d2::PooledConnection<PostgresConnectionManager<NoTls>>>);

    impl fmt::Debug for PostgresConn {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_struct("PostgresConn").finish_non_exhaustive()
        }
    }

    impl Drop for PostgresConn {
        fn drop(&mut self) {
            let Some(conn) = self.0.take() else {
                return;
            };
            if tokio::runtime::Handle::try_current().is_ok() {
                let _ = std::thread::spawn(move || drop(conn)).join();
            } else {
                drop(conn);
            }
        }
    }

    impl PostgresConn {
        pub fn query(
            &mut self,
            sql: &str,
            params: &[&(dyn ToSql + Sync)],
        ) -> std::result::Result<Vec<Row>, postgres::Error> {
            let conn = self.0.as_mut().expect("PostgresConn already dropped");
            run_off_tokio(|| conn.query(sql, params))
        }

        pub fn execute(
            &mut self,
            sql: &str,
            params: &[&(dyn ToSql + Sync)],
        ) -> std::result::Result<u64, postgres::Error> {
            let conn = self.0.as_mut().expect("PostgresConn already dropped");
            run_off_tokio(|| conn.execute(sql, params))
        }

        pub fn batch_execute(&mut self, sql: &str) -> std::result::Result<(), postgres::Error> {
            let conn = self.0.as_mut().expect("PostgresConn already dropped");
            run_off_tokio(|| conn.batch_execute(sql))
        }

        pub fn transaction(
            &mut self,
        ) -> std::result::Result<PostgresTransaction<'_>, postgres::Error> {
            let conn = self.0.as_mut().expect("PostgresConn already dropped");
            let tx = run_off_tokio(|| conn.transaction())?;
            Ok(PostgresTransaction(Some(tx)))
        }
    }

    pub struct PostgresTransaction<'conn>(Option<postgres::Transaction<'conn>>);

    impl Drop for PostgresTransaction<'_> {
        fn drop(&mut self) {
            let Some(tx) = self.0.take() else {
                return;
            };
            if tokio::runtime::Handle::try_current().is_ok() {
                std::thread::scope(|s| {
                    let _ = s.spawn(move || drop(tx)).join();
                });
            } else {
                drop(tx);
            }
        }
    }

    impl<'conn> PostgresTransaction<'conn> {
        pub fn query(
            &mut self,
            sql: &str,
            params: &[&(dyn ToSql + Sync)],
        ) -> std::result::Result<Vec<Row>, postgres::Error> {
            let tx = self.0.as_mut().expect("PostgresTransaction already consumed");
            run_off_tokio(|| tx.query(sql, params))
        }

        pub fn query_opt(
            &mut self,
            sql: &str,
            params: &[&(dyn ToSql + Sync)],
        ) -> std::result::Result<Option<Row>, postgres::Error> {
            let tx = self.0.as_mut().expect("PostgresTransaction already consumed");
            run_off_tokio(|| tx.query_opt(sql, params))
        }

        pub fn execute(
            &mut self,
            sql: &str,
            params: &[&(dyn ToSql + Sync)],
        ) -> std::result::Result<u64, postgres::Error> {
            let tx = self.0.as_mut().expect("PostgresTransaction already consumed");
            run_off_tokio(|| tx.execute(sql, params))
        }

        pub fn batch_execute(&mut self, sql: &str) -> std::result::Result<(), postgres::Error> {
            let tx = self.0.as_mut().expect("PostgresTransaction already consumed");
            run_off_tokio(|| tx.batch_execute(sql))
        }

        pub fn commit(mut self) -> std::result::Result<(), postgres::Error> {
            let tx = self.0.take().expect("PostgresTransaction already consumed");
            run_off_tokio(move || tx.commit())
        }

        pub fn rollback(mut self) -> std::result::Result<(), postgres::Error> {
            let tx = self.0.take().expect("PostgresTransaction already consumed");
            run_off_tokio(move || tx.rollback())
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod imp {
    use rusqlite::Connection;
    use std::ops::Deref;
    use std::rc::Rc;

    /// One connection, shared by everyone who asks.
    ///
    /// `Rc` rather than `Arc` because a `Connection` is `!Sync`, so wrapping
    /// it in an `Arc` would buy no `Send`/`Sync` anyway — and there is one
    /// thread here to be honest about.
    #[derive(Clone, Debug)]
    pub struct SqlitePool {
        conn: Rc<Connection>,
    }

    impl SqlitePool {
        pub fn single(conn: Connection) -> Self {
            Self { conn: Rc::new(conn) }
        }

        /// Another handle to the connection. Cannot fail; the `Result` keeps
        /// the signature identical to r2d2's so callers are written once.
        pub fn get(&self) -> Result<SqliteConn, PoolError> {
            Ok(SqliteConn(self.conn.clone()))
        }
    }

    /// The error a `get()` would return if it could. It can't, so this has no
    /// variants; it exists so `Error::SqlPoolError` has the same shape on both
    /// targets.
    #[derive(Debug, thiserror::Error)]
    pub enum PoolError {}

    #[derive(Debug)]
    pub struct SqliteConn(Rc<Connection>);

    impl Deref for SqliteConn {
        type Target = Connection;
        fn deref(&self) -> &Connection {
            &self.0
        }
    }
}

pub use imp::*;
