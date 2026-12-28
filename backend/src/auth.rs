use axum::{
    extract::{FromRequestParts, Path, Query, State},
    http::{header, request::Parts, StatusCode},
    response::{Html, IntoResponse, Redirect, Response},
    Json,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use chrono::{Duration, Utc};
use jsonwebtoken::{decode, encode, DecodingKey, EncodingKey, Header, Validation};
use rand_core::{OsRng, RngCore};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::{
    db::{ensure_default_budget_workspace, load_user_by_id, upsert_sso_user, AppState},
    models::{SsoProvider, User},
};

pub type ApiResult<T> = Result<Json<T>, (StatusCode, Json<serde_json::Value>)>;

pub fn api_error(
    status: StatusCode,
    message: impl Into<String>,
) -> (StatusCode, Json<serde_json::Value>) {
    (status, Json(json!({ "error": message.into() })))
}

pub fn db_err(e: impl std::fmt::Display) -> (StatusCode, Json<serde_json::Value>) {
    api_error(
        StatusCode::INTERNAL_SERVER_ERROR,
        format!("Erreur base de données : {e}"),
    )
}

#[derive(Debug, Serialize, Deserialize)]
pub struct SessionClaims {
    pub sub: i64,
    pub email: String,
    pub exp: usize,
    pub iat: usize,
}

pub fn create_session_jwt(user_id: i64, email: &str, secret: &str) -> Result<String, String> {
    let now = Utc::now();
    let exp = (now + Duration::days(30)).timestamp() as usize;
    let claims = SessionClaims {
        sub: user_id,
        email: email.to_string(),
        exp,
        iat: now.timestamp() as usize,
    };
    encode(
        &Header::default(),
        &claims,
        &EncodingKey::from_secret(secret.as_bytes()),
    )
    .map_err(|e| e.to_string())
}

pub struct AuthUser {
    pub user: User,
}

pub struct SuperAdmin {
    pub user: User,
}

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = (StatusCode, Json<serde_json::Value>);

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let token = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.strip_prefix("Bearer "))
            .map(ToOwned::to_owned)
            .ok_or_else(|| {
                api_error(StatusCode::UNAUTHORIZED, "Authentification SSO requise.")
            })?;

        let decoded = decode::<SessionClaims>(
            &token,
            &DecodingKey::from_secret(state.jwt_secret.as_bytes()),
            &Validation::default(),
        )
        .map_err(|_| api_error(StatusCode::UNAUTHORIZED, "Session expirée ou invalide."))?;

        let conn = state
            .db
            .lock()
            .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "DB lock error"))?;

        let user = load_user_by_id(&conn, decoded.claims.sub)
            .map_err(db_err)?
            .ok_or_else(|| api_error(StatusCode::UNAUTHORIZED, "Utilisateur introuvable."))?;
        ensure_default_budget_workspace(&conn, user.id).map_err(db_err)?;

        Ok(AuthUser { user })
    }
}

impl FromRequestParts<AppState> for SuperAdmin {
    type Rejection = (StatusCode, Json<serde_json::Value>);

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let auth = AuthUser::from_request_parts(parts, state).await?;
        if !auth.user.is_superadmin() {
            return Err(api_error(
                StatusCode::FORBIDDEN,
                "Accès réservé au Super-Admin.",
            ));
        }
        Ok(SuperAdmin { user: auth.user })
    }
}

pub fn redirect_uri_for_slug(public_base_url: &str, slug: &str) -> String {
    if slug == "oussamma" {
        if let Ok(custom) = std::env::var("OUSSAMMA_SSO_REDIRECT_URI") {
            let trimmed = custom.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    format!(
        "{}/api/auth/sso/{}/callback",
        public_base_url.trim_end_matches('/'),
        slug
    )
}

fn load_provider_by_slug(
    conn: &rusqlite::Connection,
    slug: &str,
) -> Result<Option<SsoProvider>, String> {
    conn.query_row(
        "SELECT id, slug, name, provider_type, issuer_url, authorize_url, token_url, userinfo_url,
                client_id, client_secret, scopes, is_primary, is_active, created_at
         FROM sso_providers WHERE slug = ?1",
        params![slug],
        |r| {
            Ok(SsoProvider {
                id: r.get(0)?,
                slug: r.get(1)?,
                name: r.get(2)?,
                provider_type: r.get(3)?,
                issuer_url: r.get(4)?,
                authorize_url: r.get(5)?,
                token_url: r.get(6)?,
                userinfo_url: r.get(7)?,
                client_id: r.get(8)?,
                client_secret: r.get(9)?,
                scopes: r.get(10)?,
                is_primary: r.get::<_, i64>(11)? != 0,
                is_active: r.get::<_, i64>(12)? != 0,
                created_at: r.get(13)?,
            })
        },
    )
    .optional()
    .map_err(|e| e.to_string())
}

fn random_b64(len: usize) -> String {
    let mut bytes = vec![0u8; len];
    OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

#[derive(Debug, Deserialize)]
struct OidcDiscoveryDoc {
    authorization_endpoint: Option<String>,
    token_endpoint: Option<String>,
    userinfo_endpoint: Option<String>,
}

async fn resolve_oidc_endpoints(
    http: &reqwest::Client,
    provider: &SsoProvider,
) -> Result<(String, String, String), String> {
    if !provider.authorize_url.is_empty() && !provider.token_url.is_empty() {
        return Ok((
            provider.authorize_url.clone(),
            provider.token_url.clone(),
            provider.userinfo_url.clone(),
        ));
    }
    if provider.issuer_url.is_empty() {
        return Err("URLs OIDC ou Issuer URL manquantes.".to_string());
    }
    let disc_url = format!(
        "{}/.well-known/openid-configuration",
        provider.issuer_url.trim_end_matches('/')
    );
    let resp = http
        .get(&disc_url)
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .await
        .map_err(|e| format!("Discovery error: {e}"))?;
    let doc: OidcDiscoveryDoc = resp
        .json()
        .await
        .map_err(|e| format!("Discovery JSON error: {e}"))?;
    Ok((
        doc.authorization_endpoint.unwrap_or_default(),
        doc.token_endpoint.unwrap_or_default(),
        doc.userinfo_endpoint.unwrap_or_default(),
    ))
}

fn html_error(title: &str, msg: &str) -> Response {
    Html(format!(
        r#"<!doctype html><html lang="fr"><head><meta charset="utf-8"><title>{title}</title>
        <style>body{{font-family:system-ui,sans-serif;background:#FAF6F0;color:#191C1E;display:grid;place-items:center;min-height:100vh;margin:0;padding:20px}}
        .card{{background:#fff;border-radius:16px;padding:32px;max-width:460px;box-shadow:0 8px 24px rgba(44,62,80,.08)}}
        h1{{color:#C0392B;margin:0 0 12px;font-size:22px}}p{{line-height:1.5;color:#59413d}}
        a{{display:inline-block;margin-top:16px;padding:10px 18px;border-radius:999px;background:#C0392B;color:#fff;text-decoration:none;font-weight:600}}</style>
        </head><body><div class="card"><h1>{title}</h1><p>{msg}</p><a href="/">Retour à SmartBudget</a></div></body></html>"#
    ))
    .into_response()
}

#[derive(Debug, Deserialize)]
pub struct SsoStartQuery {
    pub platform: Option<String>,
}

pub async fn sso_start_handler(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(q): Query<SsoStartQuery>,
) -> Response {
    let prov = match state
        .db
        .lock()
        .ok()
        .and_then(|c| load_provider_by_slug(&c, &slug).ok().flatten())
    {
        Some(p) if p.is_active => p,
        _ => return html_error("SSO indisponible", "Ce fournisseur SSO n'est pas actif."),
    };
    if prov.client_id.trim().is_empty() {
        return html_error(
            "SSO non configuré",
            "Veuillez renseigner OUSSAMMA_SSO_CLIENT_ID et OUSSAMMA_SSO_CLIENT_SECRET sur Coolify (ou créer le client OIDC dans oussamma.tn Backoffice).",
        );
    }
    let (auth_url, _, _) = match resolve_oidc_endpoints(&state.http_client, &prov).await {
        Ok(urls) => urls,
        Err(e) => return html_error("Erreur OIDC Discovery", &e),
    };
    let state_token = random_b64(24);
    let verifier = random_b64(32);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let redirect_uri = redirect_uri_for_slug(&state.public_base_url, &slug);
    let platform = q.platform.unwrap_or_else(|| "web".to_string());

    if let Ok(conn) = state.db.lock() {
        let now = Utc::now().timestamp();
        let _ = conn.execute("DELETE FROM oidc_states WHERE created_at < ?1", params![now - 900]);
        let _ = conn.execute(
            "INSERT INTO oidc_states (state, provider_slug, code_verifier, redirect_after, platform, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![state_token, slug, verifier, redirect_uri, platform, now],
        );
    }

    let sep = if auth_url.contains('?') { "&" } else { "?" };
    let target = format!(
        "{auth_url}{sep}response_type=code&client_id={}&redirect_uri={}&scope={}&state={}&code_challenge={}&code_challenge_method=S256",
        urlencoding::encode(prov.client_id.trim()),
        urlencoding::encode(&redirect_uri),
        urlencoding::encode(prov.scopes.trim()),
        urlencoding::encode(&state_token),
        urlencoding::encode(&challenge),
    );
    Redirect::temporary(&target).into_response()
}

#[derive(Debug, Deserialize)]
pub struct SsoCallbackQuery {
    pub code: Option<String>,
    pub state: Option<String>,
    pub error: Option<String>,
    pub error_description: Option<String>,
}

pub async fn sso_callback_oussamma_handler(
    state: State<AppState>,
    headers: axum::http::HeaderMap,
    q: Query<SsoCallbackQuery>,
) -> Response {
    sso_callback_handler(state, headers, Path("oussamma".to_string()), q).await
}

pub async fn sso_callback_handler(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Path(slug): Path<String>,
    Query(q): Query<SsoCallbackQuery>,
) -> Response {
    if let Some(err) = q.error {
        return html_error("Connexion refusée", &q.error_description.unwrap_or(err));
    }
    let (Some(code), Some(state_tok)) = (q.code, q.state) else {
        return html_error("Paramètres manquants", "Code OIDC ou state absent.");
    };

    let saved = state.db.lock().ok().and_then(|c| {
        let row = c
            .query_row(
                "SELECT code_verifier, redirect_after, platform FROM oidc_states WHERE state = ?1 AND provider_slug = ?2",
                params![state_tok, slug],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)),
            )
            .optional()
            .ok()
            .flatten();
        let _ = c.execute("DELETE FROM oidc_states WHERE state = ?1", params![state_tok]);
        row
    });
    let Some((verifier, redirect_uri, platform)) = saved else {
        return html_error("Session SSO expirée", "Veuillez relancer la connexion SSO.");
    };

    let prov = match state
        .db
        .lock()
        .ok()
        .and_then(|c| load_provider_by_slug(&c, &slug).ok().flatten())
    {
        Some(p) => p,
        None => return html_error("Fournisseur inconnu", "Fournisseur SSO introuvable."),
    };
    let (_, token_url, userinfo_url) =
        match resolve_oidc_endpoints(&state.http_client, &prov).await {
            Ok(urls) => urls,
            Err(e) => return html_error("Erreur OIDC Discovery", &e),
        };

    let tok_resp = match state
        .http_client
        .post(&token_url)
        .form(&[
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("redirect_uri", redirect_uri.as_str()),
            ("client_id", prov.client_id.trim()),
            ("client_secret", prov.client_secret.trim()),
            ("code_verifier", verifier.as_str()),
        ])
        .timeout(std::time::Duration::from_secs(15))
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => return html_error("Erreur token OIDC", &e.to_string()),
    };
    if !tok_resp.status().is_success() {
        let txt = tok_resp.text().await.unwrap_or_default();
        return html_error("Échange token OIDC échoué", &txt);
    }
    let tok_json: serde_json::Value = match tok_resp.json().await {
        Ok(v) => v,
        Err(e) => return html_error("Token JSON invalide", &e.to_string()),
    };
    let access_token = tok_json["access_token"].as_str().unwrap_or_default();
    if access_token.is_empty() {
        return html_error("Token vide", "Aucun access_token retourné par le SSO.");
    }

    let ui_resp = match state
        .http_client
        .get(&userinfo_url)
        .bearer_auth(access_token)
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => return html_error("Erreur userinfo", &e.to_string()),
    };
    let ui: serde_json::Value = match ui_resp.json().await {
        Ok(v) => v,
        Err(e) => return html_error("Userinfo JSON invalide", &e.to_string()),
    };

    let email = ui["email"].as_str().unwrap_or_default().trim().to_lowercase();
    if email.is_empty() {
        return html_error("Email manquant", "Le SSO n'a pas renvoyé d'adresse e-mail.");
    }
    let name = ui["name"]
        .as_str()
        .or_else(|| ui["preferred_username"].as_str())
        .unwrap_or("")
        .to_string();
    let avatar = ui["picture"].as_str().unwrap_or("").to_string();

    let user = {
        let Ok(conn) = state.db.lock() else {
            return html_error("Erreur interne", "DB lock failed.");
        };
        match upsert_sso_user(&conn, &email, &name, &avatar, &slug, &state.superadmin_email) {
            Ok(u) => u,
            Err(e) => return html_error("Erreur création utilisateur", &e),
        }
    };

    let jwt = match create_session_jwt(user.id, &user.email, &state.jwt_secret) {
        Ok(t) => t,
        Err(e) => return html_error("Erreur session", &e),
    };
    let ip = crate::notify::extract_ip(&headers);
    crate::notify::notify_superadmin_event("budget.oussamma.tn", &user.email, &ip, "auth.sso_login", &format!("Plateforme: {platform}"));

    if platform == "android" {
        return Redirect::temporary(&format!(
            "tn.oussamma.budget://auth#token={}",
            urlencoding::encode(&jwt)
        ))
        .into_response();
    }
    Redirect::temporary(&format!("/#token={}", urlencoding::encode(&jwt))).into_response()
}

#[derive(Debug, Deserialize)]
pub struct DevLoginInput {
    pub email: Option<String>,
    pub name: Option<String>,
}

pub async fn dev_login_handler(
    State(state): State<AppState>,
    Json(input): Json<DevLoginInput>,
) -> ApiResult<serde_json::Value> {
    if !state.allow_dev_sandbox {
        return Err(api_error(
            StatusCode::FORBIDDEN,
            "Connexion sandbox désactivée en production.",
        ));
    }
    let email = input
        .email
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| state.superadmin_email.clone());
    let name = input
        .name
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Oussama Ben Hassine".to_string());
    let user = {
        let conn = state
            .db
            .lock()
            .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "DB lock"))?;
        upsert_sso_user(&conn, &email, &name, "", "sandbox", &state.superadmin_email)
            .map_err(db_err)?
    };
    let token = create_session_jwt(user.id, &user.email, &state.jwt_secret)
        .map_err(|e| api_error(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(json!({ "token": token, "user": user })))
}

pub async fn me_handler(auth: AuthUser) -> ApiResult<User> {
    Ok(Json(auth.user))
}
