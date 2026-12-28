mod notify;
mod admin;
mod agent;
mod auth;
mod budget;
mod crypto;
mod db;
mod importer;
mod llm;
mod models;
mod sync;

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

use axum::{
    extract::State,
    http::{header, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::{delete, get, post, put},
    Json, Router,
};
use rusqlite::Connection;
use serde_json::json;
use tokio::sync::RwLock;
use tower_http::{
    compression::CompressionLayer,
    cors::{Any, CorsLayer},
    services::{ServeDir, ServeFile},
    trace::TraceLayer,
};

use crate::{
    db::{init_db, AppState},
    models::SyncedEcosystemConfig,
    sync::{list_public_sso_providers, resolve_ecosystem_config},
};

async fn health_handler() -> Json<serde_json::Value> {
    Json(json!({
        "status": "ok",
        "service": "oussamma_budget",
        "version": env!("CARGO_PKG_VERSION")
    }))
}

async fn bootstrap_handler(State(state): State<AppState>) -> Json<serde_json::Value> {
    let sync_cfg = resolve_ecosystem_config(&state, false).await;
    let providers = list_public_sso_providers(&state);
    Json(json!({
        "app": "SmartBudget",
        "public_base_url": state.public_base_url,
        "oussamma_base_url": state.oussamma_base_url,
        "allow_dev_sandbox": state.allow_dev_sandbox,
        "design": sync_cfg.design,
        "sso_providers": providers,
        "ai_enabled": sync_cfg.ai_config.enabled,
        "ai_provider": sync_cfg.ai_config.provider,
        "ai_model": sync_cfg.ai_config.model,
        "ecosystem_connected": sync_cfg.connected,
        "ecosystem_source": sync_cfg.source
    }))
}

async fn apk_download_handler() -> Response {
    let path = PathBuf::from("/app/apk/oussamma-budget.apk");
    if path.exists() {
        if let Ok(bytes) = tokio::fs::read(&path).await {
            return (
                StatusCode::OK,
                [
                    (header::CONTENT_TYPE, "application/vnd.android.package-archive"),
                    (header::CONTENT_DISPOSITION, "attachment; filename=\"oussamma-budget.apk\""),
                ],
                bytes,
            )
                .into_response();
        }
    }
    (
        StatusCode::NOT_FOUND,
        Html("<h1>APK non disponible sur ce conteneur</h1>"),
    )
        .into_response()
}

#[tokio::main]
async fn main() {
    dotenvy::dotenv().ok();
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "oussamma_budget=info,tower_http=info".into()),
        )
        .init();

    let port: u16 = std::env::var("PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(8099);
    let db_path = std::env::var("DATABASE_PATH").unwrap_or_else(|_| "./data/budget.db".to_string());
    if let Some(parent) = std::path::Path::new(&db_path).parent() {
        let _ = std::fs::create_dir_all(parent);
    }

    let conn = Connection::open(&db_path).expect("Failed to open SQLite database");
    let oussamma_base_url = std::env::var("OUSSAMMA_BASE_URL")
        .unwrap_or_else(|_| "https://oussamma.tn".to_string());
    init_db(&conn, &oussamma_base_url).expect("Failed to initialize database");

    let state = AppState {
        db: Arc::new(Mutex::new(conn)),
        jwt_secret: std::env::var("JWT_SECRET")
            .unwrap_or_else(|_| "dev-budget-oussamma-secret-key-min-32-chars".to_string()),
        public_base_url: std::env::var("PUBLIC_BASE_URL")
            .unwrap_or_else(|_| "https://budget.oussamma.tn".to_string()),
        oussamma_base_url,
        superadmin_email: std::env::var("SUPERADMIN_EMAIL")
            .unwrap_or_else(|_| "oussama@oussamma.tn".to_string()),
        allow_dev_sandbox: std::env::var("ALLOW_DEV_SANDBOX")
            .map(|v| v == "true" || v == "1")
            .unwrap_or(false),
        http_client: reqwest::Client::new(),
        cached_sync: Arc::new(RwLock::new((SyncedEcosystemConfig::default(), 0))),
    };

    let frontend_dist = std::env::var("FRONTEND_DIST")
        .unwrap_or_else(|_| "../frontend/dist".to_string());
    let index_html = format!("{frontend_dist}/index.html");

    let api_router = Router::new()
        .route("/api/health", get(health_handler))
        .route("/api/bootstrap", get(bootstrap_handler))
        .route("/api/auth/sso/{slug}/start", get(auth::sso_start_handler))
        .route("/api/auth/sso/{slug}/callback", get(auth::sso_callback_handler))
        .route("/api/auth/callback/oussamma", get(auth::sso_callback_oussamma_handler))
        .route("/callback", get(auth::sso_callback_oussamma_handler))
        .route("/api/auth/dev-login", post(auth::dev_login_handler))
        .route("/api/auth/me", get(auth::me_handler))
        .route("/api/accounts", get(budget::list_accounts_handler).post(budget::create_account_handler))
        .route("/api/accounts/{id}", delete(budget::delete_account_handler))
        .route("/api/transactions", get(budget::list_transactions_handler).post(budget::create_transaction_handler))
        .route("/api/transactions/import", post(budget::import_transactions_handler))
        .route("/api/transactions/import-file", post(budget::import_file_handler))
        .route("/api/transactions/reclassify", post(budget::reclassify_transactions_handler))
        .route("/api/transactions/reset", post(budget::reset_transactions_handler))
        .route("/api/transactions/{id}", delete(budget::delete_transaction_handler))
        .route("/api/summary", get(budget::summary_handler))
        .route("/api/budgets", post(budget::upsert_budget_handler))
        .route("/api/ai/analyze", post(budget::ai_analyze_handler))
        .route("/api/ai/reports", get(budget::list_ai_reports_handler))
        .route(
            "/api/ai/chat",
            get(budget::list_chat_handler)
                .post(agent::agent_chat_handler)
                .delete(agent::agent_clear_chat_handler),
        )
        .route(
            "/api/agent/chat",
            get(budget::list_chat_handler)
                .post(agent::agent_chat_handler)
                .delete(agent::agent_clear_chat_handler),
        )
        .route("/api/agent/alerts", get(agent::agent_alerts_handler))
        .route("/api/agent/parse-receipt", post(agent::parse_receipt_handler))
        .route("/api/admin/sso", get(admin::get_admin_sso_handler).put(admin::update_admin_sso_handler))
        .route("/api/admin/sync", post(sync::force_sync_handler))
        .route("/download/apk", get(apk_download_handler))
        .with_state(state);

    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);

    let app = api_router
        .fallback_service(
            ServeDir::new(&frontend_dist).not_found_service(ServeFile::new(&index_html)),
        )
        .layer(CompressionLayer::new())
        .layer(TraceLayer::new_for_http())
        .layer(cors);

    let addr = format!("0.0.0.0:{port}");
    tracing::info!("SmartBudget (oussamma_budget) listening on {addr}");
    let listener = tokio::net::TcpListener::bind(&addr).await.unwrap();
    axum::serve(listener, app).await.unwrap();
}
