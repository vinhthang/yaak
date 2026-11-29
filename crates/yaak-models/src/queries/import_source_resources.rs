use crate::client_db::{ClientDb, WriteDb};
use crate::error::Result;
use crate::models::{ImportSourceResource, ImportSourceResourceIden};
use sea_query::ExprTrait;
use sea_query::Keyword::CurrentTimestamp;
use sea_query::{Asterisk, Cond, Expr, OnConflict, Query};

impl<'a> ClientDb<'a> {
    pub fn list_import_source_resources(
        &self,
        import_source_id: &str,
    ) -> Result<Vec<ImportSourceResource>> {
        let stmt = Query::select()
            .from(ImportSourceResourceIden::Table)
            .column(Asterisk)
            .cond_where(Expr::col(ImportSourceResourceIden::ImportSourceId).eq(import_source_id))
            .to_owned();
        Ok(self.ctx.query_many_with(&stmt, ImportSourceResource::from_db_row)?)
    }
}

impl<'a> WriteDb<'a> {
    pub fn upsert_import_source_resource(
        &self,
        resource: &ImportSourceResource,
    ) -> Result<ImportSourceResource> {
        let stmt = Query::insert()
            .into_table(ImportSourceResourceIden::Table)
            .columns([
                ImportSourceResourceIden::CreatedAt,
                ImportSourceResourceIden::UpdatedAt,
                ImportSourceResourceIden::ImportSourceId,
                ImportSourceResourceIden::SourceKey,
                ImportSourceResourceIden::ModelType,
                ImportSourceResourceIden::ModelId,
                ImportSourceResourceIden::ContentHash,
            ])
            .values_panic([
                CurrentTimestamp.into(),
                CurrentTimestamp.into(),
                resource.import_source_id.as_str().into(),
                resource.source_key.as_str().into(),
                resource.model_type.as_str().into(),
                resource.model_id.clone().into(),
                resource.content_hash.clone().into(),
            ])
            .on_conflict(
                OnConflict::columns([
                    ImportSourceResourceIden::ImportSourceId,
                    ImportSourceResourceIden::SourceKey,
                ])
                .update_columns([
                    ImportSourceResourceIden::UpdatedAt,
                    ImportSourceResourceIden::ModelType,
                    ImportSourceResourceIden::ModelId,
                    ImportSourceResourceIden::ContentHash,
                ])
                .to_owned(),
            )
            .returning_all()
            .to_owned();

        Ok(self.ctx.insert_returning_one_with(&stmt, ImportSourceResource::from_db_row)?)
    }

    pub fn delete_import_source_resource(
        &self,
        import_source_id: &str,
        source_key: &str,
    ) -> Result<()> {
        let stmt = Query::delete()
            .from_table(ImportSourceResourceIden::Table)
            .cond_where(
                Cond::all()
                    .add(Expr::col(ImportSourceResourceIden::ImportSourceId).eq(import_source_id))
                    .add(Expr::col(ImportSourceResourceIden::SourceKey).eq(source_key)),
            )
            .to_owned();
        self.ctx.execute_delete(&stmt)?;
        Ok(())
    }

    pub fn delete_import_source_resources(&self, import_source_id: &str) -> Result<()> {
        let stmt = Query::delete()
            .from_table(ImportSourceResourceIden::Table)
            .cond_where(Expr::col(ImportSourceResourceIden::ImportSourceId).eq(import_source_id))
            .to_owned();
        self.ctx.execute_delete(&stmt)?;
        Ok(())
    }
}
