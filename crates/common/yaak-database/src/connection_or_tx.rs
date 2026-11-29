use crate::pool::SqliteConn;
#[cfg(not(target_arch = "wasm32"))]
use crate::pool::{PostgresConn, PostgresTransaction};
use rusqlite::{Connection, Statement, ToSql, Transaction};
#[cfg(not(target_arch = "wasm32"))]
use std::cell::RefCell;

#[cfg(not(target_arch = "wasm32"))]
pub trait PgClient {
    fn pg_query(
        &self,
        sql: &str,
        params: &[&(dyn postgres::types::ToSql + Sync)],
    ) -> std::result::Result<Vec<postgres::Row>, postgres::Error>;

    fn pg_execute(
        &self,
        sql: &str,
        params: &[&(dyn postgres::types::ToSql + Sync)],
    ) -> std::result::Result<u64, postgres::Error>;
}

#[cfg(not(target_arch = "wasm32"))]
impl PgClient for RefCell<PostgresTransaction<'_>> {
    fn pg_query(
        &self,
        sql: &str,
        params: &[&(dyn postgres::types::ToSql + Sync)],
    ) -> std::result::Result<Vec<postgres::Row>, postgres::Error> {
        let mut tx = self.borrow_mut();
        tx.query(sql, params)
    }

    fn pg_execute(
        &self,
        sql: &str,
        params: &[&(dyn postgres::types::ToSql + Sync)],
    ) -> std::result::Result<u64, postgres::Error> {
        let mut tx = self.borrow_mut();
        tx.execute(sql, params)
    }
}

#[allow(clippy::large_enum_variant)]
pub enum ConnectionOrTx<'a> {
    Connection(SqliteConn),
    Transaction(&'a Transaction<'a>),
    #[cfg(not(target_arch = "wasm32"))]
    PostgresConnection(RefCell<PostgresConn>),
    #[cfg(not(target_arch = "wasm32"))]
    PostgresTransaction(&'a dyn PgClient),
}

impl<'a> ConnectionOrTx<'a> {
    pub fn is_postgres(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            matches!(
                self,
                ConnectionOrTx::PostgresConnection(_) | ConnectionOrTx::PostgresTransaction(_)
            )
        }
        #[cfg(target_arch = "wasm32")]
        {
            false
        }
    }

    pub fn resolve(&self) -> &Connection {
        match self {
            ConnectionOrTx::Connection(c) => c,
            ConnectionOrTx::Transaction(c) => c,
            #[cfg(not(target_arch = "wasm32"))]
            ConnectionOrTx::PostgresConnection(_) | ConnectionOrTx::PostgresTransaction(_) => {
                panic!("Attempted to access a SQLite Connection on a PostgreSQL ConnectionOrTx")
            }
        }
    }

    pub fn prepare(&self, sql: &str) -> rusqlite::Result<Statement<'_>> {
        self.resolve().prepare(sql)
    }

    pub fn execute(&self, sql: &str, params: &[&dyn ToSql]) -> rusqlite::Result<usize> {
        self.resolve().execute(sql, params)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_postgres_mut<F, R>(&self, f: F) -> crate::error::Result<R>
    where
        F: FnOnce(&mut PgExec<'_, 'a>) -> crate::error::Result<R>,
    {
        match self {
            ConnectionOrTx::PostgresConnection(cell) => {
                let mut conn = cell.borrow_mut();
                let mut exec = PgExec::Conn(&mut conn);
                f(&mut exec)
            }
            ConnectionOrTx::PostgresTransaction(client) => {
                let mut exec = PgExec::Tx(*client);
                f(&mut exec)
            }
            ConnectionOrTx::Connection(_) | ConnectionOrTx::Transaction(_) => {
                Err(crate::error::Error::Database(
                    "Attempted PostgreSQL operation on a SQLite connection".to_string(),
                ))
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub enum PgExec<'exec, 'tx> {
    Conn(&'exec mut PostgresConn),
    Tx(&'tx dyn PgClient),
}

#[cfg(not(target_arch = "wasm32"))]
impl PgExec<'_, '_> {
    pub fn query(
        &mut self,
        sql: &str,
        params: &[&(dyn postgres::types::ToSql + Sync)],
    ) -> std::result::Result<Vec<postgres::Row>, postgres::Error> {
        match self {
            PgExec::Conn(c) => c.query(sql, params),
            PgExec::Tx(tx) => tx.pg_query(sql, params),
        }
    }

    pub fn execute(
        &mut self,
        sql: &str,
        params: &[&(dyn postgres::types::ToSql + Sync)],
    ) -> std::result::Result<u64, postgres::Error> {
        match self {
            PgExec::Conn(c) => c.execute(sql, params),
            PgExec::Tx(tx) => tx.pg_execute(sql, params),
        }
    }
}
