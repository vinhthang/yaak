use crate::client_db::{ClientDb, WriteDb};
use crate::error::Result;
use crate::models::{WebsiteCollection, WebsiteCollectionIden};
use crate::url_matcher::{MatchScore, normalize_candidate_urls, url_matches_pattern};
use crate::util::UpdateSource;
use sea_query::ExprTrait;
use sea_query::{Asterisk, Cond, Expr, Query};

#[derive(Debug, Clone)]
pub struct MatchedWebsiteCollection {
    pub collection: WebsiteCollection,
    pub score: MatchScore,
}

impl<'a> ClientDb<'a> {
    pub fn get_website_collection(&self, id: &str) -> Result<WebsiteCollection> {
        self.find_one(WebsiteCollectionIden::Id, id)
    }

    pub fn list_website_collections(&self, workspace_id: &str) -> Result<Vec<WebsiteCollection>> {
        self.find_many(WebsiteCollectionIden::WorkspaceId, workspace_id, None)
    }

    pub fn list_all_website_collections(&self) -> Result<Vec<WebsiteCollection>> {
        self.find_all()
    }

    pub fn find_website_collection_by_domain(
        &self,
        workspace_id: &str,
        domain_pattern: &str,
    ) -> Option<WebsiteCollection> {
        let stmt = Query::select()
            .from(WebsiteCollectionIden::Table)
            .column(Asterisk)
            .cond_where(
                Cond::all()
                    .add(Expr::col(WebsiteCollectionIden::WorkspaceId).eq(workspace_id))
                    .add(Expr::col(WebsiteCollectionIden::DomainPattern).eq(domain_pattern.trim())),
            )
            .to_owned();
        self.ctx.query_optional(&stmt).ok().flatten()
    }

    pub fn resolve_collections_for_url(
        &self,
        raw_url: &str,
    ) -> Result<Vec<MatchedWebsiteCollection>> {
        let candidates = normalize_candidate_urls(&[raw_url]);
        let mut matched: Vec<MatchedWebsiteCollection> = Vec::new();
        for collection in self.list_all_website_collections()? {
            let mut best: Option<MatchScore> = None;
            for cand in &candidates {
                if let Some(score) = url_matches_pattern(cand, &collection.domain_pattern) {
                    best = Some(best.map_or(score, |b| b.max(score)));
                }
                if !collection.base_url.trim().is_empty()
                    && let Some(score) = url_matches_pattern(cand, &collection.base_url)
                {
                    best = Some(best.map_or(score, |b| b.max(score)));
                }
            }
            if let Some(score) = best {
                matched.push(MatchedWebsiteCollection { collection, score });
            }
        }
        matched.sort_by(|a, b| {
            b.score.cmp(&a.score).then_with(|| a.collection.id.cmp(&b.collection.id))
        });
        Ok(matched)
    }
}

impl<'a> WriteDb<'a> {
    pub fn upsert_website_collection(
        &self,
        collection: &WebsiteCollection,
        source: &UpdateSource,
    ) -> Result<WebsiteCollection> {
        let mut to_save = collection.clone();
        if to_save.id.is_empty()
            && let Some(existing) = self
                .find_website_collection_by_domain(&to_save.workspace_id, &to_save.domain_pattern)
        {
            to_save.id = existing.id;
        }
        self.upsert(&to_save, source)
    }

    pub fn delete_website_collection(
        &self,
        collection: &WebsiteCollection,
        source: &UpdateSource,
    ) -> Result<WebsiteCollection> {
        self.delete(collection, source)
    }

    pub fn delete_website_collection_by_id(
        &self,
        id: &str,
        source: &UpdateSource,
    ) -> Result<WebsiteCollection> {
        let collection = self.get_website_collection(id)?;
        self.delete_website_collection(&collection, source)
    }
}
