use std::sync::{Arc, Mutex};

use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension};
use tokio::sync::RwLock;

use crate::models::{BudgetSettings, SyncedEcosystemConfig, User};

#[derive(Clone)]
pub struct AppState {
    pub db: Arc<Mutex<Connection>>,
    pub jwt_secret: String,
    pub public_base_url: String,
    pub oussamma_base_url: String,
    pub superadmin_email: String,
    pub allow_dev_sandbox: bool,
    pub http_client: reqwest::Client,
    pub cached_sync: Arc<RwLock<(SyncedEcosystemConfig, i64)>>,
}

pub fn init_db(conn: &Connection, oussamma_base_url: &str) -> Result<(), String> {
    conn.execute_batch(
        "
        PRAGMA journal_mode = WAL;
        PRAGMA foreign_keys = ON;

        CREATE TABLE IF NOT EXISTS users (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            email TEXT NOT NULL UNIQUE,
            name TEXT NOT NULL DEFAULT '',
            avatar TEXT NOT NULL DEFAULT '',
            role TEXT NOT NULL DEFAULT 'user',
            sso_provider TEXT NOT NULL DEFAULT 'oussamma',
            created_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS sso_providers (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            slug TEXT NOT NULL UNIQUE,
            name TEXT NOT NULL,
            provider_type TEXT NOT NULL DEFAULT 'oidc',
            issuer_url TEXT NOT NULL DEFAULT '',
            authorize_url TEXT NOT NULL DEFAULT '',
            token_url TEXT NOT NULL DEFAULT '',
            userinfo_url TEXT NOT NULL DEFAULT '',
            client_id TEXT NOT NULL DEFAULT '',
            client_secret TEXT NOT NULL DEFAULT '',
            scopes TEXT NOT NULL DEFAULT 'openid profile email',
            is_primary INTEGER NOT NULL DEFAULT 0,
            is_active INTEGER NOT NULL DEFAULT 1,
            created_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS oidc_states (
            state TEXT PRIMARY KEY,
            provider_slug TEXT NOT NULL,
            code_verifier TEXT NOT NULL,
            redirect_after TEXT NOT NULL DEFAULT '',
            platform TEXT NOT NULL DEFAULT 'web',
            created_at INTEGER NOT NULL
        );

        CREATE TABLE IF NOT EXISTS budget_settings (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            sync_client_id TEXT NOT NULL DEFAULT '',
            sync_client_secret_enc TEXT NOT NULL DEFAULT '',
            fallback_ai_provider TEXT NOT NULL DEFAULT '',
            fallback_ai_model TEXT NOT NULL DEFAULT '',
            fallback_ai_key_enc TEXT NOT NULL DEFAULT '',
            fallback_ai_endpoint TEXT NOT NULL DEFAULT '',
            currency TEXT NOT NULL DEFAULT 'EUR',
            overdraft_limit REAL NOT NULL DEFAULT 1000.0
        );

        CREATE TABLE IF NOT EXISTS accounts (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
            name TEXT NOT NULL,
            bank TEXT NOT NULL DEFAULT '',
            account_type TEXT NOT NULL DEFAULT 'checking',
            currency TEXT NOT NULL DEFAULT 'EUR',
            initial_balance REAL NOT NULL DEFAULT 0.0,
            overdraft_limit REAL NOT NULL DEFAULT 0.0,
            created_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS transactions (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
            account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
            tx_date TEXT NOT NULL,
            label TEXT NOT NULL,
            merchant TEXT NOT NULL DEFAULT '',
            category TEXT NOT NULL DEFAULT 'Divers',
            tx_type TEXT NOT NULL DEFAULT 'expense',
            amount REAL NOT NULL,
            balance_delta REAL,
            is_recurring INTEGER NOT NULL DEFAULT 0,
            notes TEXT NOT NULL DEFAULT '',
            created_at TEXT NOT NULL
        );

        CREATE INDEX IF NOT EXISTS idx_tx_user_date ON transactions(user_id, tx_date DESC);

        CREATE TABLE IF NOT EXISTS budgets (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
            category TEXT NOT NULL,
            monthly_limit REAL NOT NULL,
            UNIQUE(user_id, category)
        );

        CREATE TABLE IF NOT EXISTS ai_reports (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
            month TEXT NOT NULL,
            score INTEGER NOT NULL DEFAULT 0,
            summary TEXT NOT NULL DEFAULT '',
            report_json TEXT NOT NULL DEFAULT '{}',
            created_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS ai_chat_messages (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
            role TEXT NOT NULL,
            content TEXT NOT NULL,
            actions_json TEXT NOT NULL DEFAULT '[]',
            created_at TEXT NOT NULL
        );
        ",
    )
    .map_err(|e| e.to_string())?;

    let _ = conn.execute(
        "ALTER TABLE ai_chat_messages ADD COLUMN actions_json TEXT NOT NULL DEFAULT '[]'",
        [],
    );
    let _ = conn.execute(
        "ALTER TABLE transactions ADD COLUMN balance_delta REAL",
        [],
    );

    let now = Utc::now().to_rfc3339();
    conn.execute(
        "INSERT OR IGNORE INTO budget_settings (id) VALUES (1)",
        [],
    )
    .map_err(|e| e.to_string())?;

    // Seed primary oussamma.tn OIDC provider
    let base = oussamma_base_url.trim_end_matches('/');
    let env_cid = std::env::var("OUSSAMMA_SSO_CLIENT_ID").unwrap_or_default();
    let env_csec = std::env::var("OUSSAMMA_SSO_CLIENT_SECRET").unwrap_or_default();

    conn.execute(
        "INSERT OR IGNORE INTO sso_providers
         (slug, name, provider_type, issuer_url, authorize_url, token_url, userinfo_url, client_id, client_secret, scopes, is_primary, is_active, created_at)
         VALUES ('oussamma', 'oussamma.tn', 'oidc', ?1, ?2, ?3, ?4, ?5, ?6, 'openid profile email', 1, 1, ?7)",
        params![
            base,
            format!("{base}/oauth/authorize"),
            format!("{base}/oauth/token"),
            format!("{base}/oauth/userinfo"),
            env_cid.trim(),
            env_csec.trim(),
            now,
        ],
    )
    .map_err(|e| e.to_string())?;

    if !env_cid.trim().is_empty() && !env_csec.trim().is_empty() {
        let _ = conn.execute(
            "UPDATE sso_providers SET client_id = ?1, client_secret = ?2, is_active = 1
             WHERE slug = 'oussamma' AND (client_id = '' OR client_secret = '')",
            params![env_cid.trim(), env_csec.trim()],
        );
    }

    Ok(())
}

pub fn load_budget_settings(conn: &Connection) -> BudgetSettings {
    conn.query_row(
        "SELECT sync_client_id, sync_client_secret_enc, fallback_ai_provider, fallback_ai_model,
                fallback_ai_key_enc, fallback_ai_endpoint, currency, overdraft_limit
         FROM budget_settings WHERE id = 1",
        [],
        |r| {
            Ok(BudgetSettings {
                sync_client_id: r.get(0)?,
                sync_client_secret_enc: r.get(1)?,
                fallback_ai_provider: r.get(2)?,
                fallback_ai_model: r.get(3)?,
                fallback_ai_key_enc: r.get(4)?,
                fallback_ai_endpoint: r.get(5)?,
                currency: r.get(6)?,
                overdraft_limit: r.get(7)?,
            })
        },
    )
    .unwrap_or_default()
}

pub fn load_user_by_id(conn: &Connection, user_id: i64) -> Result<Option<User>, String> {
    conn.query_row(
        "SELECT id, email, name, avatar, role, sso_provider, created_at FROM users WHERE id = ?1",
        params![user_id],
        |r| {
            Ok(User {
                id: r.get(0)?,
                email: r.get(1)?,
                name: r.get(2)?,
                avatar: r.get(3)?,
                role: r.get(4)?,
                sso_provider: r.get(5)?,
                created_at: r.get(6)?,
            })
        },
    )
    .optional()
    .map_err(|e| e.to_string())
}

pub fn upsert_sso_user(
    conn: &Connection,
    email: &str,
    name: &str,
    avatar: &str,
    provider: &str,
    superadmin_email: &str,
) -> Result<User, String> {
    let clean_email = email.trim().to_lowercase();
    let now = Utc::now().to_rfc3339();
    let is_super = !superadmin_email.trim().is_empty()
        && clean_email == superadmin_email.trim().to_lowercase();

    let existing_id: Option<i64> = conn
        .query_row(
            "SELECT id FROM users WHERE LOWER(email) = ?1",
            params![clean_email],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;

    let user_id = if let Some(id) = existing_id {
        if is_super {
            conn.execute(
                "UPDATE users SET name = CASE WHEN ?1 != '' THEN ?1 ELSE name END,
                                  avatar = CASE WHEN ?2 != '' THEN ?2 ELSE avatar END,
                                  role = 'super-admin',
                                  sso_provider = ?3
                 WHERE id = ?4",
                params![name.trim(), avatar.trim(), provider, id],
            )
            .map_err(|e| e.to_string())?;
        } else {
            conn.execute(
                "UPDATE users SET name = CASE WHEN ?1 != '' THEN ?1 ELSE name END,
                                  avatar = CASE WHEN ?2 != '' THEN ?2 ELSE avatar END,
                                  sso_provider = ?3
                 WHERE id = ?4",
                params![name.trim(), avatar.trim(), provider, id],
            )
            .map_err(|e| e.to_string())?;
        }
        id
    } else {
        let role = if is_super { "super-admin" } else { "user" };
        conn.execute(
            "INSERT INTO users (email, name, avatar, role, sso_provider, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![clean_email, name.trim(), avatar.trim(), role, provider, now],
        )
        .map_err(|e| e.to_string())?;
        conn.last_insert_rowid()
    };

    ensure_default_budget_workspace(conn, user_id)?;
    load_user_by_id(conn, user_id)?
        .ok_or_else(|| "Impossible de charger l'utilisateur après SSO".to_string())
}

pub fn ensure_default_budget_workspace(conn: &Connection, user_id: i64) -> Result<(), String> {
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM accounts WHERE user_id = ?1",
            params![user_id],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;

    if count == 0 {
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO accounts (user_id, name, bank, account_type, currency, initial_balance, overdraft_limit, created_at)
             VALUES (?1, 'Compte Principal', 'Société Générale', 'checking', 'EUR', 0.0, 1000.0, ?2)",
            params![user_id, now],
        )
        .map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT INTO accounts (user_id, name, bank, account_type, currency, initial_balance, overdraft_limit, created_at)
             VALUES (?1, 'Revolut EUR', 'Revolut', 'checking', 'EUR', 0.0, 0.0, ?2)",
            params![user_id, now],
        )
        .map_err(|e| e.to_string())?;

        // Default monthly budget limits
        let defaults = [
            ("Logement", 1100.0),
            ("Énergie", 200.0),
            ("Assurances", 160.0),
            ("Télécom", 70.0),
            ("Courses", 250.0),
            ("Restauration", 200.0),
            ("Transport", 200.0),
            ("Retraits Tunisie", 300.0),
            ("Sport & Loisirs", 120.0),
            ("Abonnements", 60.0),
        ];
        for (cat, limit) in defaults {
            let _ = conn.execute(
                "INSERT OR IGNORE INTO budgets (user_id, category, monthly_limit) VALUES (?1, ?2, ?3)",
                params![user_id, cat, limit],
            );
        }
    }
    Ok(())
}
