use crate::connection_or_tx::ConnectionOrTx;
use crate::error::Error::ModelNotFound;
use crate::error::Result;
use crate::row::DbRow;
use crate::traits::UpsertModelInfo;
use crate::update_source::UpdateSource;
use sea_query::ExprTrait;
use sea_query::{
    Asterisk, DeleteStatement, Expr, Func, InsertStatement, IntoColumnRef, IntoIden, OnConflict,
    Query, SelectStatement, SimpleExpr, SqliteQueryBuilder, UpdateStatement,
};
use sea_query_rusqlite::RusqliteBinder;
use std::fmt::Debug;

pub struct DbContext<'a> {
    conn: ConnectionOrTx<'a>,
}

impl<'a> DbContext<'a> {
    pub fn new(conn: ConnectionOrTx<'a>) -> Self {
        Self { conn }
    }

    pub fn conn(&self) -> &ConnectionOrTx<'a> {
        &self.conn
    }

    pub fn is_postgres(&self) -> bool {
        self.conn.is_postgres()
    }

    pub fn find_one<M>(
        &self,
        col: impl IntoColumnRef + IntoIden + Clone,
        value: impl Into<SimpleExpr> + Debug,
    ) -> Result<M>
    where
        M: UpsertModelInfo,
    {
        let value_debug = format!("{:?}", value);
        let value_expr = value.into();
        let stmt = Query::select()
            .from(M::table_name())
            .column(Asterisk)
            .cond_where(Expr::col(col.clone()).eq(value_expr))
            .to_owned();

        match self.query_optional::<M>(&stmt)? {
            Some(result) => Ok(result),
            None => Err(ModelNotFound(format!(
                r#"table "{}" {} == {}"#,
                M::table_name().into_iden(),
                col.into_iden(),
                value_debug
            ))),
        }
    }

    pub fn find_optional<M>(
        &self,
        col: impl IntoColumnRef,
        value: impl Into<SimpleExpr>,
    ) -> Option<M>
    where
        M: UpsertModelInfo,
    {
        let stmt = Query::select()
            .from(M::table_name())
            .column(Asterisk)
            .cond_where(Expr::col(col).eq(value))
            .to_owned();
        self.query_optional(&stmt).ok().flatten()
    }

    pub fn find_all<M>(&self) -> Result<Vec<M>>
    where
        M: UpsertModelInfo,
    {
        let (order_by_col, order_by_dir) = M::order_by();
        let stmt = Query::select()
            .from(M::table_name())
            .column(Asterisk)
            .order_by(order_by_col, order_by_dir)
            .to_owned();
        self.query_many(&stmt)
    }

    pub fn find_many<M>(
        &self,
        col: impl IntoColumnRef,
        value: impl Into<SimpleExpr>,
        limit: Option<u64>,
    ) -> Result<Vec<M>>
    where
        M: UpsertModelInfo,
    {
        let (order_by_col, order_by_dir) = M::order_by();
        let mut stmt = Query::select()
            .from(M::table_name())
            .column(Asterisk)
            .cond_where(Expr::col(col).eq(value))
            .order_by(order_by_col, order_by_dir)
            .to_owned();
        if let Some(limit) = limit {
            stmt.limit(limit);
        }
        self.query_many(&stmt)
    }

    pub fn query_many<M: UpsertModelInfo>(&self, stmt: &SelectStatement) -> Result<Vec<M>> {
        self.query_many_with(stmt, |row| M::from_row(row))
    }

    pub fn query_optional<M: UpsertModelInfo>(&self, stmt: &SelectStatement) -> Result<Option<M>> {
        self.query_optional_with(stmt, |row| M::from_row(row))
    }

    pub fn query_many_with<T>(
        &self,
        stmt: &SelectStatement,
        mut map_row: impl FnMut(&DbRow<'_>) -> Result<T>,
    ) -> Result<Vec<T>> {
        if self.conn.is_postgres() {
            #[cfg(not(target_arch = "wasm32"))]
            {
                let (sql, pg_values) = crate::pg::build_postgres(stmt)?;
                let params = crate::pg::PgValue::as_params(&pg_values);
                self.conn.with_postgres_mut(|pg| {
                    let rows = pg.query(&sql, &params)?;
                    rows.iter().map(|r| map_row(&DbRow::Postgres(r))).collect()
                })
            }
            #[cfg(target_arch = "wasm32")]
            unreachable!()
        } else {
            let (sql, params) = stmt.build_rusqlite(SqliteQueryBuilder);
            let mut prepared = self.conn.resolve().prepare(sql.as_str())?;
            let mut rows = prepared.query(&*params.as_params())?;
            let mut out = Vec::new();
            while let Some(row) = rows.next()? {
                out.push(map_row(&DbRow::Sqlite(row))?);
            }
            Ok(out)
        }
    }

    pub fn query_optional_with<T>(
        &self,
        stmt: &SelectStatement,
        map_row: impl FnOnce(&DbRow<'_>) -> Result<T>,
    ) -> Result<Option<T>> {
        if self.conn.is_postgres() {
            #[cfg(not(target_arch = "wasm32"))]
            {
                let (sql, pg_values) = crate::pg::build_postgres(stmt)?;
                let params = crate::pg::PgValue::as_params(&pg_values);
                self.conn.with_postgres_mut(|pg| {
                    let rows = pg.query(&sql, &params)?;
                    match rows.first() {
                        Some(r) => Ok(Some(map_row(&DbRow::Postgres(r))?)),
                        None => Ok(None),
                    }
                })
            }
            #[cfg(target_arch = "wasm32")]
            unreachable!()
        } else {
            let (sql, params) = stmt.build_rusqlite(SqliteQueryBuilder);
            let mut prepared = self.conn.resolve().prepare(sql.as_str())?;
            let mut rows = prepared.query(&*params.as_params())?;
            match rows.next()? {
                Some(row) => Ok(Some(map_row(&DbRow::Sqlite(row))?)),
                None => Ok(None),
            }
        }
    }

    pub fn insert_returning_one_with<T>(
        &self,
        stmt: &InsertStatement,
        map_row: impl FnOnce(&DbRow<'_>) -> Result<T>,
    ) -> Result<T> {
        if self.conn.is_postgres() {
            #[cfg(not(target_arch = "wasm32"))]
            {
                let (sql, pg_values) = crate::pg::build_postgres(stmt)?;
                let params = crate::pg::PgValue::as_params(&pg_values);
                self.conn.with_postgres_mut(|pg| {
                    let rows = pg.query(&sql, &params)?;
                    let row = rows.first().ok_or_else(|| {
                        crate::error::Error::Database(
                            "INSERT ... RETURNING yielded no rows".to_string(),
                        )
                    })?;
                    map_row(&DbRow::Postgres(row))
                })
            }
            #[cfg(target_arch = "wasm32")]
            unreachable!()
        } else {
            let (sql, params) = stmt.build_rusqlite(SqliteQueryBuilder);
            let mut prepared = self.conn.resolve().prepare(sql.as_str())?;
            let mut rows = prepared.query(&*params.as_params())?;
            let row = rows.next()?.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
            map_row(&DbRow::Sqlite(row))
        }
    }

    pub fn execute_update(&self, stmt: &UpdateStatement) -> Result<usize> {
        if self.conn.is_postgres() {
            #[cfg(not(target_arch = "wasm32"))]
            {
                let (sql, pg_values) = crate::pg::build_postgres(stmt)?;
                let params = crate::pg::PgValue::as_params(&pg_values);
                self.conn.with_postgres_mut(|pg| Ok(pg.execute(&sql, &params)? as usize))
            }
            #[cfg(target_arch = "wasm32")]
            unreachable!()
        } else {
            let (sql, params) = stmt.build_rusqlite(SqliteQueryBuilder);
            Ok(self.conn.execute(sql.as_str(), &params.as_params())?)
        }
    }

    pub fn execute_delete(&self, stmt: &DeleteStatement) -> Result<usize> {
        if self.conn.is_postgres() {
            #[cfg(not(target_arch = "wasm32"))]
            {
                let (sql, pg_values) = crate::pg::build_postgres(stmt)?;
                let params = crate::pg::PgValue::as_params(&pg_values);
                self.conn.with_postgres_mut(|pg| Ok(pg.execute(&sql, &params)? as usize))
            }
            #[cfg(target_arch = "wasm32")]
            unreachable!()
        } else {
            let (sql, params) = stmt.build_rusqlite(SqliteQueryBuilder);
            Ok(self.conn.execute(sql.as_str(), &params.as_params())?)
        }
    }

    /// Upsert a model. Returns `(model, created)` where `created` is true if a new row was inserted.
    pub fn upsert<M>(&self, model: &M, source: &UpdateSource) -> Result<(M, bool)>
    where
        M: UpsertModelInfo + Clone,
    {
        let id_iden = M::id_column().into_iden();
        let id_val = model.get_id();
        let other_values = model.clone().insert_values(source)?;

        let mut column_vec = vec![id_iden.clone()];
        let mut value_vec =
            vec![if id_val.is_empty() { M::generate_id().into() } else { id_val.into() }];

        for (col, val) in other_values {
            value_vec.push(val.into());
            column_vec.push(col.into_iden());
        }

        let on_conflict =
            OnConflict::column(id_iden).update_columns(M::update_columns()).to_owned();

        if self.conn.is_postgres() {
            #[cfg(not(target_arch = "wasm32"))]
            {
                let stmt = Query::insert()
                    .into_table(M::table_name())
                    .columns(column_vec)
                    .values_panic(value_vec)
                    .on_conflict(on_conflict)
                    .returning(Query::returning().exprs(vec![
                        Expr::col(Asterisk),
                        Expr::cust("(xmax = 0) AS _yaak_created"),
                    ]))
                    .to_owned();

                let (sql, pg_values) = crate::pg::build_postgres(&stmt)?;
                let params = crate::pg::PgValue::as_params(&pg_values);
                self.conn.with_postgres_mut(|pg| {
                    let rows = pg.query(&sql, &params)?;
                    let row = rows.first().ok_or_else(|| {
                        crate::error::Error::Database(
                            "UPSERT ... RETURNING yielded no rows".to_string(),
                        )
                    })?;
                    let model = M::from_row(&DbRow::Postgres(row))?;
                    let created: bool = row.try_get("_yaak_created")?;
                    Ok((model, created))
                })
            }
            #[cfg(target_arch = "wasm32")]
            unreachable!()
        } else {
            let (sql, params) = Query::insert()
                .into_table(M::table_name())
                .columns(column_vec)
                .values_panic(value_vec)
                .on_conflict(on_conflict)
                .returning(Query::returning().exprs(vec![
                    Expr::col(Asterisk),
                    Expr::expr(Func::cust("last_insert_rowid")),
                    Expr::col("rowid"),
                ]))
                .build_rusqlite(SqliteQueryBuilder);

            let mut stmt = self.conn.resolve().prepare(sql.as_str())?;
            let mut rows = stmt.query(&*params.as_params())?;
            let row = rows.next()?.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
            let m = M::from_row(&DbRow::Sqlite(row))?;
            let rowid: i64 = row.get("rowid")?;
            let last_rowid: i64 = row.get("last_insert_rowid()")?;
            Ok((m, rowid == last_rowid))
        }
    }

    /// Bulk-delete all rows matching a column value with a single statement.
    /// Returns the number of rows deleted.
    pub fn delete_many<M>(
        &self,
        col: impl IntoColumnRef,
        value: impl Into<SimpleExpr>,
    ) -> Result<usize>
    where
        M: UpsertModelInfo,
    {
        let stmt = Query::delete()
            .from_table(M::table_name())
            .cond_where(Expr::col(col).eq(value))
            .to_owned();
        self.execute_delete(&stmt)
    }

    /// Delete a model by its ID. Returns the number of rows deleted.
    pub fn delete<M>(&self, m: &M) -> Result<usize>
    where
        M: UpsertModelInfo,
    {
        let stmt = Query::delete()
            .from_table(M::table_name())
            .cond_where(Expr::col(M::id_column().into_iden()).eq(m.get_id()))
            .to_owned();
        self.execute_delete(&stmt)
    }
}
