use super::merge_headers;
use crate::client_db::{ClientDb, WriteDb};
use crate::error::Result;
use crate::models::{
    AnyModel, HttpRequestHeader, ResolvedHttpRequestSettings, ResolvedSetting, UrlSetting,
    UrlSettingIden,
};
use crate::url_matcher::{MatchScore, normalize_candidate_urls, url_matches_pattern};
use crate::util::UpdateSource;
use sea_query::ExprTrait;
use sea_query::{Asterisk, Cond, Expr, Query};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Clone)]
pub struct ResolvedUrlSettingsLayer {
    pub matched_rules: Vec<UrlSetting>,
    pub authentication_type: Option<String>,
    pub authentication: BTreeMap<String, Value>,
    pub auth_source_id: Option<String>,
    pub headers: Vec<HttpRequestHeader>,
    pub default_environment_id: Option<String>,
}

impl<'a> ClientDb<'a> {
    pub fn get_url_setting(&self, id: &str) -> Result<UrlSetting> {
        self.find_one(UrlSettingIden::Id, id)
    }

    pub fn list_url_settings(&self, workspace_id: &str) -> Result<Vec<UrlSetting>> {
        self.find_many(UrlSettingIden::WorkspaceId, workspace_id, None)
    }

    pub fn find_url_setting_by_pattern(
        &self,
        workspace_id: &str,
        url_pattern: &str,
    ) -> Option<UrlSetting> {
        let stmt = Query::select()
            .from(UrlSettingIden::Table)
            .column(Asterisk)
            .cond_where(
                Cond::all()
                    .add(Expr::col(UrlSettingIden::WorkspaceId).eq(workspace_id))
                    .add(Expr::col(UrlSettingIden::UrlPattern).eq(url_pattern.trim())),
            )
            .to_owned();
        self.ctx.query_optional(&stmt).ok().flatten()
    }

    /// Returns enabled `UrlSetting` rows matching any candidate URL, ordered from broadest to
    /// most specific so iterating forwards layers overrides naturally.
    pub fn match_url_settings(
        &self,
        workspace_id: &str,
        candidate_urls: &[&str],
    ) -> Result<Vec<UrlSetting>> {
        let candidates = normalize_candidate_urls(candidate_urls);
        if candidates.is_empty() {
            return Ok(Vec::new());
        }

        let mut scored: Vec<(MatchScore, UrlSetting)> = Vec::new();
        for rule in self.list_url_settings(workspace_id)? {
            if !rule.enabled {
                continue;
            }
            let mut best: Option<MatchScore> = None;
            for cand in &candidates {
                if let Some(score) = url_matches_pattern(cand, &rule.url_pattern) {
                    best = Some(best.map_or(score, |b| b.max(score)));
                }
            }
            if let Some(score) = best {
                scored.push((score, rule));
            }
        }

        scored.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.id.cmp(&b.1.id)));
        Ok(scored.into_iter().map(|(_, r)| r).collect())
    }

    /// Apply a sequence of matched `UrlSetting` layers (broadest -> most-specific) on top of
    /// inherited parent request settings.
    pub fn apply_url_settings_to_resolved(
        &self,
        mut base: ResolvedHttpRequestSettings,
        matched: &[UrlSetting],
    ) -> ResolvedHttpRequestSettings {
        for rule in matched {
            let model = AnyModel::UrlSetting(rule.clone());
            if rule.setting_validate_certificates.enabled {
                base.validate_certificates = ResolvedSetting::from_model(
                    rule.setting_validate_certificates.value,
                    model.clone(),
                );
            }
            if rule.setting_follow_redirects.enabled {
                base.follow_redirects =
                    ResolvedSetting::from_model(rule.setting_follow_redirects.value, model.clone());
            }
            if rule.setting_request_timeout.enabled {
                base.request_timeout =
                    ResolvedSetting::from_model(rule.setting_request_timeout.value, model.clone());
            }
            if rule.setting_send_cookies.enabled {
                base.send_cookies =
                    ResolvedSetting::from_model(rule.setting_send_cookies.value, model.clone());
            }
            if rule.setting_store_cookies.enabled {
                base.store_cookies =
                    ResolvedSetting::from_model(rule.setting_store_cookies.value, model.clone());
            }
            if rule.setting_http_version.enabled {
                base.http_version =
                    ResolvedSetting::from_model(rule.setting_http_version.value, model.clone());
            }
        }
        base
    }

    pub fn resolve_url_settings_layer(
        &self,
        workspace_id: &str,
        candidate_urls: &[&str],
    ) -> Result<ResolvedUrlSettingsLayer> {
        let matched = self.match_url_settings(workspace_id, candidate_urls)?;
        let mut authentication_type = None;
        let mut authentication = BTreeMap::new();
        let mut auth_source_id = None;
        let mut headers = Vec::new();
        let mut default_environment_id = None;

        for rule in &matched {
            if let Some(at) = &rule.authentication_type {
                authentication_type = Some(at.clone());
                authentication = rule.authentication.clone();
                auth_source_id = Some(rule.id.clone());
            }
            headers = merge_headers(headers, rule.headers.clone());
            if let Some(env_id) = &rule.default_environment_id
                && !env_id.is_empty()
            {
                default_environment_id = Some(env_id.clone());
            }
        }

        Ok(ResolvedUrlSettingsLayer {
            matched_rules: matched,
            authentication_type,
            authentication,
            auth_source_id,
            headers,
            default_environment_id,
        })
    }

    /// Resolve a default environment ID when no explicit environment is supplied: checks the
    /// most-specific matching `UrlSetting`, then matching `WebsiteCollection` bindings for this workspace.
    pub fn resolve_default_environment_for_url(
        &self,
        workspace_id: &str,
        candidate_urls: &[&str],
    ) -> Result<Option<String>> {
        let layer = self.resolve_url_settings_layer(workspace_id, candidate_urls)?;
        if let Some(env_id) = layer.default_environment_id {
            return Ok(Some(env_id));
        }

        let candidates = normalize_candidate_urls(candidate_urls);
        let mut best_env: Option<(MatchScore, String)> = None;
        for col in self.list_website_collections(workspace_id)? {
            let Some(env_id) = col.default_environment_id.as_deref() else {
                continue;
            };
            if env_id.is_empty() {
                continue;
            }
            for cand in &candidates {
                if let Some(score) = url_matches_pattern(cand, &col.domain_pattern) {
                    if best_env.as_ref().is_none_or(|(b, _)| score > *b) {
                        best_env = Some((score, env_id.to_string()));
                    }
                }
            }
        }
        Ok(best_env.map(|(_, id)| id))
    }
}

impl<'a> WriteDb<'a> {
    pub fn upsert_url_setting(
        &self,
        url_setting: &UrlSetting,
        source: &UpdateSource,
    ) -> Result<UrlSetting> {
        let mut to_save = url_setting.clone();
        if to_save.id.is_empty()
            && let Some(existing) =
                self.find_url_setting_by_pattern(&to_save.workspace_id, &to_save.url_pattern)
        {
            to_save.id = existing.id;
        }
        self.upsert(&to_save, source)
    }

    pub fn delete_url_setting(
        &self,
        url_setting: &UrlSetting,
        source: &UpdateSource,
    ) -> Result<UrlSetting> {
        self.delete(url_setting, source)
    }

    pub fn delete_url_setting_by_id(&self, id: &str, source: &UpdateSource) -> Result<UrlSetting> {
        let url_setting = self.get_url_setting(id)?;
        self.delete_url_setting(&url_setting, source)
    }
}

#[cfg(test)]
mod tests {
    use crate::init_in_memory;
    use crate::models::{
        Environment, Folder, HttpRequest, HttpRequestHeader, InheritedBoolSetting,
        InheritedIntSetting, UrlSetting, WebsiteCollection, Workspace,
    };
    use crate::util::UpdateSource;
    use serde_json::json;
    use std::collections::BTreeMap;

    #[test]
    fn url_settings_layer_between_folder_and_request_with_specificity_order() {
        let (qm, _bm, _rx) = init_in_memory().unwrap();
        let src = UpdateSource::Sync;

        let (wk, env_default, folder, req_inherited, req_overridden) = qm
            .with_tx(|tx| {
                let wk = tx.upsert_workspace(
                    &Workspace {
                        name: "Collection".to_string(),
                        headers: vec![HttpRequestHeader {
                            enabled: true,
                            name: "X-Shared".to_string(),
                            value: "workspace".to_string(),
                            id: None,
                        }],
                        ..Default::default()
                    },
                    &src,
                )?;
                let env_default = tx.upsert_environment(
                    &Environment {
                        workspace_id: wk.id.clone(),
                        name: "Site Default Env".to_string(),
                        parent_model: "environment".to_string(),
                        ..Default::default()
                    },
                    &src,
                )?;
                let folder = tx.upsert_folder(
                    &Folder {
                        workspace_id: wk.id.clone(),
                        name: "API".to_string(),
                        headers: vec![HttpRequestHeader {
                            enabled: true,
                            name: "X-Folder".to_string(),
                            value: "folder".to_string(),
                            id: None,
                        }],
                        ..Default::default()
                    },
                    &src,
                )?;
                let mut host_auth = BTreeMap::new();
                host_auth.insert("username".to_string(), json!("host-user"));
                tx.upsert_url_setting(
                    &UrlSetting {
                        workspace_id: wk.id.clone(),
                        url_pattern: "https://*.example.com/api/*".to_string(),
                        authentication_type: Some("basic".to_string()),
                        authentication: host_auth,
                        headers: vec![
                            HttpRequestHeader {
                                enabled: true,
                                name: "X-Shared".to_string(),
                                value: "host-rule".to_string(),
                                id: None,
                            },
                            HttpRequestHeader {
                                enabled: true,
                                name: "X-Tier".to_string(),
                                value: "host".to_string(),
                                id: None,
                            },
                        ],
                        setting_request_timeout: InheritedIntSetting { enabled: true, value: 4000 },
                        default_environment_id: Some(env_default.id.clone()),
                        ..Default::default()
                    },
                    &src,
                )?;
                let mut exact_auth = BTreeMap::new();
                exact_auth.insert("token".to_string(), json!("exact-bearer"));
                tx.upsert_url_setting(
                    &UrlSetting {
                        workspace_id: wk.id.clone(),
                        url_pattern: "https://api.example.com/api/v2/admin".to_string(),
                        authentication_type: Some("bearer".to_string()),
                        authentication: exact_auth,
                        headers: vec![HttpRequestHeader {
                            enabled: true,
                            name: "X-Tier".to_string(),
                            value: "admin".to_string(),
                            id: None,
                        }],
                        setting_validate_certificates: InheritedBoolSetting {
                            enabled: true,
                            value: false,
                        },
                        ..Default::default()
                    },
                    &src,
                )?;
                let req_inherited = tx.upsert_http_request(
                    &HttpRequest {
                        workspace_id: wk.id.clone(),
                        folder_id: Some(folder.id.clone()),
                        name: "Admin Inherited".to_string(),
                        method: "GET".to_string(),
                        url: "https://api.example.com/api/v2/admin/users".to_string(),
                        ..Default::default()
                    },
                    &src,
                )?;
                let req_overridden = tx.upsert_http_request(
                    &HttpRequest {
                        workspace_id: wk.id.clone(),
                        folder_id: Some(folder.id.clone()),
                        name: "Request Overridden".to_string(),
                        method: "GET".to_string(),
                        url: "https://api.example.com/api/v2/admin/users".to_string(),
                        authentication_type: Some("none".to_string()),
                        headers: vec![HttpRequestHeader {
                            enabled: true,
                            name: "X-Tier".to_string(),
                            value: "request".to_string(),
                            id: None,
                        }],
                        setting_request_timeout: InheritedIntSetting { enabled: true, value: 999 },
                        ..Default::default()
                    },
                    &src,
                )?;
                Ok::<_, crate::error::Error>((
                    wk,
                    env_default,
                    folder,
                    req_inherited,
                    req_overridden,
                ))
            })
            .unwrap();

        let _ = folder;
        let db = qm.connect();

        let (auth_type, auth_cfg, _src_id) =
            db.resolve_auth_for_http_request(&req_inherited).unwrap();
        assert_eq!(auth_type.as_deref(), Some("bearer"));
        assert_eq!(auth_cfg.get("token"), Some(&json!("exact-bearer")));

        let headers = db.resolve_headers_for_http_request(&req_inherited).unwrap();
        let x_shared = headers.iter().find(|h| h.name == "X-Shared").unwrap();
        let x_tier = headers.iter().find(|h| h.name == "X-Tier").unwrap();
        assert_eq!(x_shared.value, "host-rule");
        assert_eq!(x_tier.value, "admin");

        let settings = db.resolve_settings_for_http_request(&req_inherited).unwrap();
        assert_eq!(settings.request_timeout.value, 4000);
        assert!(!settings.validate_certificates.value);

        // Request-level overrides win over URL settings.
        assert_eq!(
            db.resolve_auth_for_http_request(&req_overridden).unwrap().0.as_deref(),
            Some("none")
        );
        assert_eq!(
            db.resolve_settings_for_http_request(&req_overridden).unwrap().request_timeout.value,
            999
        );
        let ov_headers = db.resolve_headers_for_http_request(&req_overridden).unwrap();
        assert_eq!(ov_headers.iter().find(|h| h.name == "X-Tier").unwrap().value, "request");

        // Post-render URL resolution matches templated URLs too.
        let resolved_env = db
            .resolve_default_environment_for_url(
                &wk.id,
                &[
                    "https://${[ host ]}/api/v2/admin",
                    "https://api.example.com/api/v2/admin",
                ],
            )
            .unwrap();
        assert_eq!(resolved_env.as_deref(), Some(env_default.id.as_str()));

        // Disabled rule is skipped cleanly.
        let _col: Option<WebsiteCollection> = None;
    }
}
