use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct User {
    pub id: i64,
    pub email: String,
    pub name: String,
    pub avatar: String,
    pub role: String,
    pub sso_provider: String,
    pub created_at: String,
}

impl User {
    pub fn is_superadmin(&self) -> bool {
        self.role.eq_ignore_ascii_case("super-admin")
            || self.role.eq_ignore_ascii_case("superadmin")
            || self.role.eq_ignore_ascii_case("admin")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PublicSsoProvider {
    pub slug: String,
    pub name: String,
    pub provider_type: String,
    pub is_primary: bool,
    pub configured: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SsoProvider {
    pub id: i64,
    pub slug: String,
    pub name: String,
    pub provider_type: String,
    pub issuer_url: String,
    pub authorize_url: String,
    pub token_url: String,
    pub userinfo_url: String,
    pub client_id: String,
    pub client_secret: String,
    pub scopes: String,
    pub is_primary: bool,
    pub is_active: bool,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DesignConfig {
    #[serde(default = "default_theme")]
    pub theme: String,
    #[serde(default)]
    pub custom_accent: String,
}

fn default_theme() -> String {
    "sand-espresso".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AiConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub endpoint_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SyncedEcosystemConfig {
    pub connected: bool,
    pub source: String,
    pub synced_at: Option<String>,
    pub superadmin_email: String,
    pub design: DesignConfig,
    pub ai_config: AiConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct BudgetSettings {
    pub sync_client_id: String,
    pub sync_client_secret_enc: String,
    pub fallback_ai_provider: String,
    pub fallback_ai_model: String,
    pub fallback_ai_key_enc: String,
    pub fallback_ai_endpoint: String,
    pub currency: String,
    pub overdraft_limit: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Account {
    pub id: i64,
    pub user_id: i64,
    pub name: String,
    pub bank: String,
    pub account_type: String,
    pub currency: String,
    pub initial_balance: f64,
    pub current_balance: f64,
    pub overdraft_limit: f64,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Transaction {
    pub id: i64,
    pub user_id: i64,
    pub account_id: i64,
    pub account_name: String,
    pub tx_date: String,
    pub label: String,
    pub merchant: String,
    pub category: String,
    pub tx_type: String, // "expense" | "income" | "transfer"
    pub amount: f64,     // always positive
    pub is_recurring: bool,
    pub notes: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BudgetCategory {
    pub id: i64,
    pub user_id: i64,
    pub category: String,
    pub monthly_limit: f64,
    pub spent: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiInsightReport {
    pub id: i64,
    pub user_id: i64,
    pub month: String,
    pub score: i64,
    pub summary: String,
    pub report_json: serde_json::Value,
    pub created_at: String,
}
