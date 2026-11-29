use crate::client_db::{ClientDb, WriteDb};
use crate::error::Result;
use crate::models::{RequestFormat, RequestFormatIden};
use crate::url_matcher::url_matches_pattern;
use crate::util::UpdateSource;
use sea_query::ExprTrait;
use sea_query::{Asterisk, Cond, Expr, Query};

impl<'a> ClientDb<'a> {
    pub fn get_request_format(&self, id: &str) -> Result<RequestFormat> {
        self.find_one(RequestFormatIden::Id, id)
    }

    pub fn list_request_formats(&self, workspace_id: &str) -> Result<Vec<RequestFormat>> {
        self.find_many(RequestFormatIden::WorkspaceId, workspace_id, None)
    }

    pub fn list_all_request_formats(&self) -> Result<Vec<RequestFormat>> {
        self.find_all()
    }

    pub fn get_request_format_by_request_id(
        &self,
        workspace_id: &str,
        request_id: &str,
    ) -> Option<RequestFormat> {
        let stmt = Query::select()
            .from(RequestFormatIden::Table)
            .column(Asterisk)
            .cond_where(
                Cond::all()
                    .add(Expr::col(RequestFormatIden::WorkspaceId).eq(workspace_id))
                    .add(Expr::col(RequestFormatIden::RequestId).eq(request_id)),
            )
            .to_owned();
        self.ctx.query_optional(&stmt).ok().flatten()
    }

    pub fn find_request_formats_by_url(
        &self,
        workspace_id: Option<&str>,
        method: Option<&str>,
        url: &str,
    ) -> Result<Vec<RequestFormat>> {
        let formats = match workspace_id {
            Some(wid) => self.list_request_formats(wid)?,
            None => self.list_all_request_formats()?,
        };
        let method_upper = method.map(|m| m.trim().to_uppercase());
        let trimmed_url = url.trim();

        let mut exact_or_wildcard = Vec::new();
        for fmt in formats {
            if let Some(ref m) = method_upper
                && !fmt.method.eq_ignore_ascii_case(m)
            {
                continue;
            }
            if template_url_matches(&fmt.url_template, trimmed_url) {
                exact_or_wildcard.push(fmt);
            }
        }
        Ok(exact_or_wildcard)
    }
}

fn template_url_matches(url_template: &str, candidate_url: &str) -> bool {
    if url_template.eq_ignore_ascii_case(candidate_url) {
        return true;
    }
    let mut wildcard_pat = String::with_capacity(url_template.len());
    let mut chars = url_template.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '{' {
            for inner in chars.by_ref() {
                if inner == '}' {
                    break;
                }
            }
            wildcard_pat.push('*');
        } else {
            wildcard_pat.push(c);
        }
    }
    url_matches_pattern(candidate_url, &wildcard_pat).is_some()
        || url_matches_pattern(candidate_url, url_template).is_some()
}

impl<'a> WriteDb<'a> {
    pub fn upsert_request_format(
        &self,
        request_format: &RequestFormat,
        source: &UpdateSource,
    ) -> Result<RequestFormat> {
        let mut to_save = request_format.clone();
        if to_save.id.is_empty()
            && let Some(req_id) = to_save.request_id.as_deref()
            && !req_id.is_empty()
            && let Some(existing) =
                self.get_request_format_by_request_id(&to_save.workspace_id, req_id)
        {
            to_save.id = existing.id;
        }
        self.upsert(&to_save, source)
    }

    pub fn delete_request_format(
        &self,
        request_format: &RequestFormat,
        source: &UpdateSource,
    ) -> Result<RequestFormat> {
        self.delete(request_format, source)
    }

    pub fn delete_request_format_by_id(
        &self,
        id: &str,
        source: &UpdateSource,
    ) -> Result<RequestFormat> {
        let format = self.get_request_format(id)?;
        self.delete_request_format(&format, source)
    }
}
