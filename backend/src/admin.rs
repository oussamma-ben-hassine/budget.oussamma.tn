use axum::{extract::State, http::StatusCode, Json};
use rusqlite::params;
use serde::Deserialize;
use serde_json::json;

use crate::{
    auth::{api_error, db_err, redirect_uri_for_slug, ApiResult, SuperAdmin},
    crypto,
    db::{load_budget_settings, AppState},
    sync::resolve_ecosystem_config,
};

pub async fn get_admin_sso_handler(
    State(state): State<AppState>,
    _admin: SuperAdmin,
) -> ApiResult<serde_json::Value> {
    let sync_cfg = resolve_ecosystem_config(&state, false).await;
    let conn = state
        .db
        .lock()
        .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "DB lock"))?;
    let settings = load_budget_settings(&conn);

    let mut stmt = conn
        .prepare(
            "SELECT slug, name, provider_type, issuer_url, authorize_url, token_url, userinfo_url,
                    client_id, client_secret, scopes, is_primary, is_active
             FROM sso_providers ORDER BY is_primary DESC, id ASC",
        )
        .map_err(db_err)?;

    let providers: Vec<serde_json::Value> = stmt
        .query_map([], |r| {
            let slug: String = r.get(0)?;
            let cid: String = r.get(7)?;
            let csec: String = r.get(8)?;
            Ok(json!({
                "slug": slug,
                "name": r.get::<_, String>(1)?,
                "provider_type": r.get::<_, String>(2)?,
                "issuer_url": r.get::<_, String>(3)?,
                "authorize_url": r.get::<_, String>(4)?,
                "token_url": r.get::<_, String>(5)?,
                "userinfo_url": r.get::<_, String>(6)?,
                "client_id": cid,
                "has_secret": !csec.trim().is_empty(),
                "scopes": r.get::<_, String>(9)?,
                "is_primary": r.get::<_, i64>(10)? != 0,
                "is_active": r.get::<_, i64>(11)? != 0,
                "redirect_uri": redirect_uri_for_slug(&state.public_base_url, &slug)
            }))
        })
        .map_err(db_err)?
        .flatten()
        .collect();

    Ok(Json(json!({
        "providers": providers,
        "sync_client_id": settings.sync_client_id,
        "has_sync_secret": !settings.sync_client_secret_enc.is_empty(),
        "fallback_ai_provider": settings.fallback_ai_provider,
        "fallback_ai_model": settings.fallback_ai_model,
        "has_fallback_ai_key": !settings.fallback_ai_key_enc.is_empty(),
        "fallback_ai_endpoint": settings.fallback_ai_endpoint,
        "ecosystem_sync": {
            "connected": sync_cfg.connected,
            "source": sync_cfg.source,
            "synced_at": sync_cfg.synced_at,
            "ai_enabled": sync_cfg.ai_config.enabled,
            "ai_provider": sync_cfg.ai_config.provider,
            "ai_model": sync_cfg.ai_config.model,
        }
    })))
}

#[derive(Debug, Deserialize)]
pub struct UpdateSsoInput {
    pub slug: Option<String>,
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
    pub sync_client_id: Option<String>,
    pub sync_client_secret: Option<String>,
    pub fallback_ai_provider: Option<String>,
    pub fallback_ai_model: Option<String>,
    pub fallback_ai_key: Option<String>,
    pub fallback_ai_endpoint: Option<String>,
}

pub async fn update_admin_sso_handler(
    State(state): State<AppState>,
    _admin: SuperAdmin,
    Json(input): Json<UpdateSsoInput>,
) -> ApiResult<serde_json::Value> {
    let slug = input.slug.unwrap_or_else(|| "oussamma".to_string());
    {
        let conn = state
            .db
            .lock()
            .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "DB lock"))?;

        if let Some(cid) = input.client_id {
            conn.execute(
                "UPDATE sso_providers SET client_id = ?1 WHERE slug = ?2",
                params![cid.trim(), slug],
            )
            .map_err(db_err)?;
        }
        if let Some(csec) = input.client_secret {
            if !csec.trim().is_empty() {
                conn.execute(
                    "UPDATE sso_providers SET client_secret = ?1 WHERE slug = ?2",
                    params![csec.trim(), slug],
                )
                .map_err(db_err)?;
            }
        }
        if let Some(scid) = input.sync_client_id {
            conn.execute(
                "UPDATE budget_settings SET sync_client_id = ?1 WHERE id = 1",
                params![scid.trim()],
            )
            .map_err(db_err)?;
        }
        if let Some(scsec) = input.sync_client_secret {
            if !scsec.trim().is_empty() {
                let enc = crypto::encrypt(&state.jwt_secret, scsec.trim());
                conn.execute(
                    "UPDATE budget_settings SET sync_client_secret_enc = ?1 WHERE id = 1",
                    params![enc],
                )
                .map_err(db_err)?;
            }
        }
        if let Some(p) = input.fallback_ai_provider {
            conn.execute(
                "UPDATE budget_settings SET fallback_ai_provider = ?1 WHERE id = 1",
                params![p.trim()],
            )
            .map_err(db_err)?;
        }
        if let Some(m) = input.fallback_ai_model {
            conn.execute(
                "UPDATE budget_settings SET fallback_ai_model = ?1 WHERE id = 1",
                params![m.trim()],
            )
            .map_err(db_err)?;
        }
        if let Some(ep) = input.fallback_ai_endpoint {
            conn.execute(
                "UPDATE budget_settings SET fallback_ai_endpoint = ?1 WHERE id = 1",
                params![ep.trim()],
            )
            .map_err(db_err)?;
        }
        if let Some(key) = input.fallback_ai_key {
            if !key.trim().is_empty() {
                let enc = crypto::encrypt(&state.jwt_secret, key.trim());
                conn.execute(
                    "UPDATE budget_settings SET fallback_ai_key_enc = ?1 WHERE id = 1",
                    params![enc],
                )
                .map_err(db_err)?;
            }
        }
    }

    let cfg = resolve_ecosystem_config(&state, true).await;
    Ok(Json(json!({
        "ok": true,
        "ai_enabled": cfg.ai_config.enabled,
        "ai_provider": cfg.ai_config.provider,
        "ai_model": cfg.ai_config.model
    })))
}
