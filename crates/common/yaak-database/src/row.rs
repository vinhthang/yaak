use crate::error::{Error, Result};
use chrono::NaiveDateTime;

/// A column selector across SQLite and PostgreSQL rows.
pub trait DbColumnIndex: Copy {
    fn get_sqlite<T: rusqlite::types::FromSql>(
        self,
        row: &rusqlite::Row<'_>,
    ) -> rusqlite::Result<T>;
    #[cfg(not(target_arch = "wasm32"))]
    fn get_postgres<T: for<'b> postgres::types::FromSql<'b>>(
        self,
        row: &postgres::Row,
    ) -> std::result::Result<T, postgres::Error>;
}

impl DbColumnIndex for &str {
    fn get_sqlite<T: rusqlite::types::FromSql>(
        self,
        row: &rusqlite::Row<'_>,
    ) -> rusqlite::Result<T> {
        row.get(self)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn get_postgres<T: for<'b> postgres::types::FromSql<'b>>(
        self,
        row: &postgres::Row,
    ) -> std::result::Result<T, postgres::Error> {
        row.try_get(self)
    }
}

impl DbColumnIndex for usize {
    fn get_sqlite<T: rusqlite::types::FromSql>(
        self,
        row: &rusqlite::Row<'_>,
    ) -> rusqlite::Result<T> {
        row.get(self)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn get_postgres<T: for<'b> postgres::types::FromSql<'b>>(
        self,
        row: &postgres::Row,
    ) -> std::result::Result<T, postgres::Error> {
        row.try_get(self)
    }
}

/// Backend-agnostic database row borrowed during query result mapping.
pub enum DbRow<'a> {
    Sqlite(&'a rusqlite::Row<'a>),
    #[cfg(not(target_arch = "wasm32"))]
    Postgres(&'a postgres::Row),
}

impl DbRow<'_> {
    pub fn get<T: FromDbValue>(&self, col: impl DbColumnIndex) -> Result<T> {
        T::from_db_value(self, col)
    }
}

pub trait FromDbValue: Sized {
    fn from_db_value(row: &DbRow<'_>, col: impl DbColumnIndex) -> Result<Self>;
}

macro_rules! impl_from_db_value {
    ($($t:ty),* $(,)?) => {
        $(
            impl FromDbValue for $t {
                fn from_db_value(row: &DbRow<'_>, col: impl DbColumnIndex) -> Result<Self> {
                    match row {
                        DbRow::Sqlite(r) => col.get_sqlite::<$t>(r).map_err(Error::from),
                        #[cfg(not(target_arch = "wasm32"))]
                        DbRow::Postgres(r) => col.get_postgres::<$t>(r).map_err(Error::from),
                    }
                }
            }
        )*
    };
}

impl_from_db_value!(
    String,
    Option<String>,
    bool,
    Option<bool>,
    i32,
    Option<i32>,
    i64,
    Option<i64>,
    f32,
    Option<f32>,
    f64,
    Option<f64>,
    Vec<u8>,
    Option<Vec<u8>>,
    NaiveDateTime,
    Option<NaiveDateTime>,
);
