use crate::client_db::{ClientDb, WriteDb};
use crate::error::Result;
use crate::models::{PluginKeyValue, PluginKeyValueIden};
use sea_query::ExprTrait;
use sea_query::Keyword::CurrentTimestamp;
use sea_query::{Asterisk, Cond, Expr, OnConflict, Query};

impl<'a> ClientDb<'a> {
    pub fn get_plugin_key_value(&self, plugin_name: &str, key: &str) -> Option<PluginKeyValue> {
        let stmt = Query::select()
            .from(PluginKeyValueIden::Table)
            .column(Asterisk)
            .cond_where(
                Cond::all()
                    .add(Expr::col(PluginKeyValueIden::PluginName).eq(plugin_name))
                    .add(Expr::col(PluginKeyValueIden::Key).eq(key)),
            )
            .to_owned();
        self.ctx.query_optional_with(&stmt, PluginKeyValue::from_db_row).ok().flatten()
    }
}

impl<'a> WriteDb<'a> {
    pub fn set_plugin_key_value(
        &self,
        plugin_name: &str,
        key: &str,
        value: &str,
    ) -> (PluginKeyValue, bool) {
        let existing = self.get_plugin_key_value(plugin_name, key);

        let stmt = Query::insert()
            .into_table(PluginKeyValueIden::Table)
            .columns([
                PluginKeyValueIden::CreatedAt,
                PluginKeyValueIden::UpdatedAt,
                PluginKeyValueIden::PluginName,
                PluginKeyValueIden::Key,
                PluginKeyValueIden::Value,
            ])
            .values_panic([
                CurrentTimestamp.into(),
                CurrentTimestamp.into(),
                plugin_name.into(),
                key.into(),
                value.into(),
            ])
            .on_conflict(
                OnConflict::columns([PluginKeyValueIden::PluginName, PluginKeyValueIden::Key])
                    .update_columns([PluginKeyValueIden::UpdatedAt, PluginKeyValueIden::Value])
                    .to_owned(),
            )
            .returning_all()
            .to_owned();

        let m = self
            .ctx
            .insert_returning_one_with(&stmt, PluginKeyValue::from_db_row)
            .expect("Failed to upsert PluginKeyValue");

        (m, existing.is_none())
    }

    pub fn delete_plugin_key_value(&self, namespace: &str, key: &str) -> Result<bool> {
        if self.get_plugin_key_value(namespace, key).is_none() {
            return Ok(false);
        };

        let stmt = Query::delete()
            .from_table(PluginKeyValueIden::Table)
            .cond_where(
                Cond::all()
                    .add(Expr::col(PluginKeyValueIden::PluginName).eq(namespace))
                    .add(Expr::col(PluginKeyValueIden::Key).eq(key)),
            )
            .to_owned();
        self.ctx.execute_delete(&stmt)?;
        Ok(true)
    }
}
