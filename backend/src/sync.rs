use axum::{extract::State, http::StatusCode, Json};
use chrono::Utc;
use rusqlite::OptionalExtension;
use serde::Deserialize;
use serde_json::json;

use crate::{
    auth::{api_error, ApiResult, SuperAdmin},
    crypto,
    db::{load_budget_settings, AppState},
    models::{AiConfig, DesignConfig, PublicSsoProvider, SyncedEcosystemConfig},
};

#[derive(Debug, Deserialize)]
struct ParentBootstrapPartial {
    #[serde(default)]
    design: DesignConfig,
}

#[derive(Debug, Deserialize)]
struct ParentEcosystemSync {
    synced_at: Option<String>,
    superadmin_email: Option<String>,
    design: Option<DesignConfig>,
    ai_config: Option<AiConfig>,
}

fn load_login_client(state: &AppState) -> (String, String) {
    if let Ok(conn) = state.db.lock() {
        if let Ok(Some(row)) = conn
            .query_row(
                "SELECT client_id, client_secret FROM sso_providers WHERE slug = 'oussamma'",
                [],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
        {
            return row;
        }
    }
    (String::new(), String::new())
}

fn load_sync_client(state: &AppState) -> (String, String) {
    let settings = state.db.lock().ok().map(|c| load_budget_settings(&c));
    if let Some(s) = settings {
        if !s.sync_client_id.trim().is_empty() {
            let secret =
                crypto::decrypt(&state.jwt_secret, &s.sync_client_secret_enc).unwrap_or_default();
            if !secret.is_empty() {
                return (s.sync_client_id, secret);
            }
        }
    }
    if let (Ok(id), Ok(sec)) = (
        std::env::var("OUSSAMMA_SYNC_CLIENT_ID"),
        std::env::var("OUSSAMMA_SYNC_CLIENT_SECRET"),
    ) {
        if !id.trim().is_empty() && !sec.trim().is_empty() {
            return (id.trim().to_string(), sec.trim().to_string());
        }
    }
    load_login_client(state)
}

pub fn load_fallback_ai(state: &AppState) -> Option<AiConfig> {
    if let Ok(conn) = state.db.lock() {
        let s = load_budget_settings(&conn);
        if !s.fallback_ai_provider.trim().is_empty() {
            let key =
                crypto::decrypt(&state.jwt_secret, &s.fallback_ai_key_enc).unwrap_or_default();
            return Some(AiConfig {
                enabled: true,
                provider: s.fallback_ai_provider,
                model: s.fallback_ai_model,
                api_key: key,
                endpoint_url: s.fallback_ai_endpoint,
            });
        }
    }
    if let Ok(key) = std::env::var("GEMINI_API_KEY") {
        if !key.trim().is_empty() {
            return Some(AiConfig {
                enabled: true,
                provider: "gemini".to_string(),
                model: std::env::var("GEMINI_MODEL").unwrap_or_else(|_| "gemini-2.0-flash".to_string()),
                api_key: key.trim().to_string(),
                endpoint_url: String::new(),
            });
        }
    }
    if let Ok(key) = std::env::var("OPENAI_API_KEY") {
        if !key.trim().is_empty() {
            return Some(AiConfig {
                enabled: true,
                provider: "openai".to_string(),
                model: std::env::var("OPENAI_MODEL").unwrap_or_else(|_| "gpt-4o-mini".to_string()),
                api_key: key.trim().to_string(),
                endpoint_url: std::env::var("OPENAI_BASE_URL").unwrap_or_default(),
            });
        }
    }
    None
}

pub async fn resolve_ecosystem_config(
    state: &AppState,
    force_refresh: bool,
) -> SyncedEcosystemConfig {
    let now_ts = Utc::now().timestamp();
    if !force_refresh {
        let guard = state.cached_sync.read().await;
        if guard.1 > 0 && now_ts - guard.1 < 60 {
            return guard.0.clone();
        }
    }

    let base = state.oussamma_base_url.trim_end_matches('/');
    let (cid, csec) = load_sync_client(state);
    let mut sync_hint: Option<String> = None;

    if !cid.trim().is_empty() && !csec.trim().is_empty() {
        match state
            .http_client
            .get(format!("{base}/api/admin/ecosystem-sync"))
            .header("X-Oidc-Client-Id", cid.trim())
            .header("X-Oidc-Client-Secret", csec.trim())
            .timeout(std::time::Duration::from_secs(6))
            .send()
            .await
        {
            Ok(resp) => {
                if resp.status().is_success() {
                    if let Ok(parsed) = resp.json::<ParentEcosystemSync>().await {
                        let ai = parsed
                            .ai_config
                            .filter(|a| a.enabled)
                            .or_else(|| load_fallback_ai(state))
                            .unwrap_or_default();
                        let cfg = SyncedEcosystemConfig {
                            connected: true,
                            source: "oussamma.tn/api/admin/ecosystem-sync (Thème + IA)".to_string(),
                            synced_at: parsed.synced_at.or_else(|| Some(Utc::now().to_rfc3339())),
                            superadmin_email: parsed
                                .superadmin_email
                                .filter(|s| !s.trim().is_empty())
                                .unwrap_or_else(|| state.superadmin_email.clone()),
                            design: parsed.design.unwrap_or_default(),
                            ai_config: ai,
                        };
                        *state.cached_sync.write().await = (cfg.clone(), now_ts);
                        return cfg;
                    }
                } else {
                    let st = resp.status();
                    sync_hint = Some(format!(
                        "Sync IA refusé par oussamma.tn (HTTP {st} — vérifiez que le client Sync a le rôle super-admin uniquement sur oussamma.tn)"
                    ));
                }
            }
            Err(e) => {
                sync_hint = Some(format!("Erreur réseau sync oussamma.tn : {e}"));
            }
        }
    }

    if let Ok(resp) = state
        .http_client
        .get(format!("{base}/api/bootstrap"))
        .timeout(std::time::Duration::from_secs(5))
        .send()
        .await
    {
        if resp.status().is_success() {
            if let Ok(parsed) = resp.json::<ParentBootstrapPartial>().await {
                let ai = load_fallback_ai(state).unwrap_or_default();
                let cfg = SyncedEcosystemConfig {
                    connected: true,
                    source: if ai.enabled {
                        "oussamma.tn/api/bootstrap + IA locale".to_string()
                    } else if let Some(hint) = sync_hint {
                        hint
                    } else {
                        "oussamma.tn/api/bootstrap (Thème sync — configurez le Client Sync pour l'IA)".to_string()
                    },
                    synced_at: Some(Utc::now().to_rfc3339()),
                    superadmin_email: state.superadmin_email.clone(),
                    design: parsed.design,
                    ai_config: ai,
                };
                *state.cached_sync.write().await = (cfg.clone(), now_ts);
                return cfg;
            }
        }
    }

    let fallback = load_fallback_ai(state).unwrap_or_default();
    let cfg = SyncedEcosystemConfig {
        connected: false,
        source: if fallback.enabled {
            format!("IA locale active ({})", fallback.provider)
        } else {
            "Mode hors-ligne (fallback analytique actif)".to_string()
        },
        synced_at: None,
        superadmin_email: state.superadmin_email.clone(),
        design: DesignConfig::default(),
        ai_config: fallback,
    };
    *state.cached_sync.write().await = (cfg.clone(), now_ts);
    cfg
}

pub fn list_public_sso_providers(state: &AppState) -> Vec<PublicSsoProvider> {
    let Ok(conn) = state.db.lock() else {
        return Vec::new();
    };
    let Ok(mut stmt) = conn.prepare(
        "SELECT slug, name, provider_type, is_primary, client_id
         FROM sso_providers WHERE is_active = 1 ORDER BY is_primary DESC, id ASC",
    ) else {
        return Vec::new();
    };
    stmt.query_map([], |r| {
        let cid: String = r.get(4)?;
        Ok(PublicSsoProvider {
            slug: r.get(0)?,
            name: r.get(1)?,
            provider_type: r.get(2)?,
            is_primary: r.get::<_, i64>(3)? != 0,
            configured: !cid.trim().is_empty(),
        })
    })
    .map(|rows| rows.flatten().collect())
    .unwrap_or_default()
}

pub async fn force_sync_handler(
    State(state): State<AppState>,
    _admin: SuperAdmin,
) -> ApiResult<serde_json::Value> {
    let cfg = resolve_ecosystem_config(&state, true).await;
    if cfg.source.is_empty() {
        return Err(api_error(StatusCode::BAD_GATEWAY, "Sync indisponible"));
    }
    Ok(Json(json!({
        "connected": cfg.connected,
        "source": cfg.source,
        "synced_at": cfg.synced_at,
        "design": cfg.design,
        "ai_enabled": cfg.ai_config.enabled,
        "ai_provider": cfg.ai_config.provider,
        "ai_model": cfg.ai_config.model
    })))
}
