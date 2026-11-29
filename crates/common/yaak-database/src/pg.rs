use bytes::BytesMut;
use chrono::NaiveDateTime;
use postgres::types::{IsNull, ToSql, Type, to_sql_checked};
use sea_query::{PostgresQueryBuilder, QueryStatementWriter, Values};
use std::error::Error as StdError;

/// `Sync`-safe wrapper over `sea_query::Value` variants supported by PostgreSQL.
#[derive(Debug, Clone)]
pub enum PgValue {
    Bool(Option<bool>),
    SmallInt(Option<i16>),
    Int(Option<i32>),
    BigInt(Option<i64>),
    Float(Option<f32>),
    Double(Option<f64>),
    String(Option<String>),
    Bytes(Option<Vec<u8>>),
    ChronoDateTime(Option<NaiveDateTime>),
}

impl PgValue {
    pub fn from_sea_value(value: sea_query::Value) -> crate::error::Result<Self> {
        let converted = match value {
            sea_query::Value::Bool(v) => Self::Bool(v),
            sea_query::Value::TinyInt(v) => Self::SmallInt(v.map(i16::from)),
            sea_query::Value::SmallInt(v) => Self::SmallInt(v),
            sea_query::Value::Int(v) => Self::Int(v),
            sea_query::Value::BigInt(v) => Self::BigInt(v),
            sea_query::Value::TinyUnsigned(v) => Self::SmallInt(v.map(i16::from)),
            sea_query::Value::SmallUnsigned(v) => Self::Int(v.map(i32::from)),
            sea_query::Value::Unsigned(v) => Self::BigInt(v.map(i64::from)),
            sea_query::Value::BigUnsigned(v) => match v {
                Some(n) => Self::BigInt(Some(i64::try_from(n).map_err(|_| {
                    crate::error::Error::Database(format!(
                        "Unsigned 64-bit value {n} exceeds PostgreSQL BIGINT range"
                    ))
                })?)),
                None => Self::BigInt(None),
            },
            sea_query::Value::Float(v) => Self::Float(v),
            sea_query::Value::Double(v) => Self::Double(v),
            sea_query::Value::String(v) => Self::String(v),
            sea_query::Value::Char(v) => Self::String(v.map(|c| c.to_string())),
            sea_query::Value::Bytes(v) => Self::Bytes(v),
            sea_query::Value::ChronoDateTime(v) => Self::ChronoDateTime(v),
            other => {
                return Err(crate::error::Error::Database(format!(
                    "Unsupported sea_query::Value for PostgreSQL binding: {other:?}"
                )));
            }
        };
        Ok(converted)
    }

    pub fn from_values(values: Values) -> crate::error::Result<Vec<PgValue>> {
        values.0.into_iter().map(Self::from_sea_value).collect()
    }

    pub fn as_params(values: &[PgValue]) -> Vec<&(dyn ToSql + Sync)> {
        values.iter().map(|v| v as &(dyn ToSql + Sync)).collect()
    }
}

impl ToSql for PgValue {
    fn to_sql(
        &self,
        ty: &Type,
        out: &mut BytesMut,
    ) -> std::result::Result<IsNull, Box<dyn StdError + Sync + Send>> {
        match self {
            PgValue::Bool(v) => v.to_sql(ty, out),
            PgValue::SmallInt(v) => v.to_sql(ty, out),
            PgValue::Int(v) => v.to_sql(ty, out),
            PgValue::BigInt(v) => v.to_sql(ty, out),
            PgValue::Float(v) => v.to_sql(ty, out),
            PgValue::Double(v) => v.to_sql(ty, out),
            PgValue::String(v) => v.to_sql(ty, out),
            PgValue::Bytes(v) => v.to_sql(ty, out),
            PgValue::ChronoDateTime(v) => v.to_sql(ty, out),
        }
    }

    fn accepts(ty: &Type) -> bool {
        matches!(
            *ty,
            Type::BOOL
                | Type::INT2
                | Type::INT4
                | Type::INT8
                | Type::FLOAT4
                | Type::FLOAT8
                | Type::TEXT
                | Type::VARCHAR
                | Type::BPCHAR
                | Type::NAME
                | Type::BYTEA
                | Type::TIMESTAMP
                | Type::TIMESTAMPTZ
                | Type::UNKNOWN
        )
    }

    to_sql_checked!();
}

pub fn build_postgres<S>(stmt: &S) -> crate::error::Result<(String, Vec<PgValue>)>
where
    S: QueryStatementWriter,
{
    let (sql, values) = stmt.build(PostgresQueryBuilder);
    Ok((sql, PgValue::from_values(values)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;
    use sea_query::{Expr, ExprTrait, Iden, Query};

    #[derive(Iden)]
    enum Sample {
        Table,
        Id,
        Count,
    }

    #[test]
    fn converts_sea_query_values_and_rejects_u64_overflow() {
        assert!(matches!(
            PgValue::from_sea_value(sea_query::Value::Bool(Some(true))).unwrap(),
            PgValue::Bool(Some(true))
        ));
        assert!(matches!(
            PgValue::from_sea_value(sea_query::Value::Int(None)).unwrap(),
            PgValue::Int(None)
        ));
        assert!(matches!(
            PgValue::from_sea_value(sea_query::Value::Float(Some(1.5))).unwrap(),
            PgValue::Float(Some(v)) if (v - 1.5).abs() < f32::EPSILON
        ));
        assert!(matches!(
            PgValue::from_sea_value(sea_query::Value::Double(Some(2.25))).unwrap(),
            PgValue::Double(Some(v)) if (v - 2.25).abs() < f64::EPSILON
        ));
        let dt = NaiveDate::from_ymd_opt(2026, 11, 29).unwrap().and_hms_opt(12, 0, 0).unwrap();
        assert!(matches!(
            PgValue::from_sea_value(sea_query::Value::ChronoDateTime(Some(dt))).unwrap(),
            PgValue::ChronoDateTime(Some(v)) if v == dt
        ));
        assert!(PgValue::from_sea_value(sea_query::Value::BigUnsigned(Some(u64::MAX))).is_err());
    }

    #[test]
    fn to_sql_encodes_values_and_typed_nulls() {
        let mut buf = BytesMut::new();
        assert!(matches!(
            PgValue::Int(Some(42)).to_sql(&Type::INT4, &mut buf).unwrap(),
            IsNull::No
        ));
        assert_eq!(i32::from_be_bytes(buf[..4].try_into().unwrap()), 42);

        buf.clear();
        assert!(matches!(
            PgValue::String(None).to_sql(&Type::TEXT, &mut buf).unwrap(),
            IsNull::Yes
        ));
    }

    #[test]
    fn build_postgres_generates_dollar_placeholders() {
        let stmt = Query::select()
            .from(Sample::Table)
            .columns([Sample::Id, Sample::Count])
            .cond_where(Expr::col(Sample::Count).gt(7i32))
            .to_owned();
        let (sql, vals) = build_postgres(&stmt).unwrap();
        assert!(sql.contains("$1"));
        assert_eq!(vals.len(), 1);
    }
}
