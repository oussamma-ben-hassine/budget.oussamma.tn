use std::collections::HashMap;

use axum::{
    extract::{Multipart, Path, Query, State},
    http::StatusCode,
    Json,
};
use chrono::Utc;
use rusqlite::{params, OptionalExtension};
use serde::Deserialize;
use serde_json::json;

use crate::{
    auth::{api_error, db_err, ApiResult, AuthUser},
    db::AppState,
    importer::{extract_pdf_layout_text, extract_sg_closing_balance, parse_statement_text, ParsedTx},
    llm::{call_llm, extract_json},
    models::{Account, AiInsightReport, BudgetCategory, Transaction},
    sync::resolve_ecosystem_config,
};

pub fn auto_categorize(label: &str, tx_type_hint: Option<&str>) -> (&'static str, &'static str, bool) {
    let low = label.to_lowercase();
    if low.contains("pocket") {
        return ("Transfert interne", "transfer", false);
    }
    if (low.contains("revolut") || low.contains("bq revo") || low.contains("revof"))
        && (low.contains("vir") || low.contains("transf") || low.contains("8417") || low.contains("oussama ben hassine"))
    {
        return ("Transfert interne", "transfer", false);
    }
    if low.contains("paiement envoyé par m. oussama ben hassine")
        || low.contains("fr7630003040330005015833025")
        || low.contains("recharge via *8417")
    {
        return ("Transfert interne", "transfer", false);
    }
    if low.contains("paiement 4x") {
        return ("Paiement 4X", "expense", false);
    }
    if low.contains("salaire") || low.contains("akkodis") {
        return ("Salaire", "income", true);
    }
    if low.contains("loyer") || low.contains("samir dar") {
        return ("Logement", "expense", true);
    }
    if low.contains("totalenergies") && (low.contains("electricite") || low.contains("gaz") || low.contains("prlv") || low.contains("prelevement")) {
        return ("Énergie", "expense", true);
    }
    if low.contains("avanssur") || low.contains("direct assurance") || low.contains("lolivier") || low.contains("sogecap") || low.contains("assurance") {
        return ("Assurances", "expense", true);
    }
    if low.contains("free mobile") || low.contains("free telecom") || low.contains("bouygues") || low.contains("orange") || low.contains("sfr") {
        return ("Télécom", "expense", true);
    }
    if low.contains("commission d'intervention") || low.contains("lettre info") || low.contains("sobrio") || low.contains("frais d'abonnement") || low.contains("agios") {
        return ("Frais bancaires", "expense", false);
    }
    if low.contains("tnd") || low.contains("borj louzi") || low.contains("soukra") {
        return ("Retraits Tunisie", "expense", false);
    }
    if low.contains("retrait dab") || low.contains("retrait d'espèces") {
        return ("Retraits DAB", "expense", false);
    }
    if low.contains("esso") || low.contains("relais") || low.contains("sanef") || low.contains("idfm") || low.contains("ratp") || low.contains("sncf") || low.contains("easypark") || low.contains("indigo") || low.contains("total") {
        return ("Transport", "expense", false);
    }
    if low.contains("lidl") || low.contains("ab bazar") || low.contains("halles") || low.contains("msa") || low.contains("carrefour") || low.contains("auchan") || low.contains("leclerc") || low.contains("franprix") || low.contains("boulangerie") || low.contains("epi d'or") || low.contains("delices mell") {
        return ("Courses", "expense", false);
    }
    if low.contains("deliveroo") || low.contains("uber eat") || low.contains("sodexo") || low.contains("edenred") || low.contains("tacos") || low.contains("alipa") || low.contains("soleil du jardin") || low.contains("cafe") || low.contains("café") || low.contains("crepe") || low.contains("trattoria") || low.contains("honest greens") || low.contains("paradis du fruit") || low.contains("il naturale") || low.contains("cook") || low.contains("jasmin") || low.contains("marina") || low.contains("q102") || low.contains("magma") || low.contains("chapaty") {
        return ("Restauration", "expense", false);
    }
    if low.contains("franconville fitness") || low.contains("on air") || low.contains("padel") || low.contains("playtomic") || low.contains("decathlon") || low.contains("anybuddy") || low.contains("helloasso") || low.contains("gazelle events") || low.contains("le loft") || low.contains("villa marquise") {
        return ("Sport & Loisirs", "expense", false);
    }
    if low.contains("google") || low.contains("ovh") || low.contains("netflix") || low.contains("spotify") || low.contains("apple") || low.contains("openai") {
        return ("Abonnements", "expense", true);
    }
    if let Some(t) = tx_type_hint {
        if t == "income" {
            return ("Remboursements & Revenus", "income", false);
        }
    }
    ("Divers", "expense", false)
}

pub async fn list_accounts_handler(
    State(state): State<AppState>,
    auth: AuthUser,
) -> ApiResult<Vec<Account>> {
    let conn = state
        .db
        .lock()
        .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "DB lock"))?;
    let mut stmt = conn
        .prepare(
            "SELECT a.id, a.user_id, a.name, a.bank, a.account_type, a.currency, a.initial_balance, a.overdraft_limit, a.created_at,
                    COALESCE((SELECT SUM(
                        COALESCE(
                            t.balance_delta,
                            CASE
                                WHEN t.tx_type = 'income' THEN t.amount
                                WHEN t.tx_type = 'expense' THEN -t.amount
                                WHEN t.tx_type = 'transfer' AND (
                                    LOWER(t.label) LIKE '%vir inst re%' OR
                                    LOWER(t.label) LIKE '%vir recu%' OR
                                    LOWER(t.label) LIKE '%recharge%' OR
                                    LOWER(t.label) LIKE '%paiement reçu%'
                                ) THEN t.amount
                                WHEN t.tx_type = 'transfer' THEN -t.amount
                                ELSE 0
                            END
                        )
                    ) FROM transactions t WHERE t.account_id = a.id), 0.0)
             FROM accounts a WHERE a.user_id = ?1 ORDER BY a.id ASC",
        )
        .map_err(db_err)?;

    let list = stmt
        .query_map(params![auth.user.id], |r| {
            let init_bal: f64 = r.get(6)?;
            let delta: f64 = r.get(9)?;
            Ok(Account {
                id: r.get(0)?,
                user_id: r.get(1)?,
                name: r.get(2)?,
                bank: r.get(3)?,
                account_type: r.get(4)?,
                currency: r.get(5)?,
                initial_balance: init_bal,
                current_balance: ((init_bal + delta) * 100.0).round() / 100.0,
                overdraft_limit: r.get(7)?,
                created_at: r.get(8)?,
            })
        })
        .map_err(db_err)?
        .flatten()
        .collect();
    Ok(Json(list))
}

#[derive(Debug, Deserialize)]
pub struct CreateAccountInput {
    pub name: String,
    pub bank: Option<String>,
    pub account_type: Option<String>,
    pub currency: Option<String>,
    pub initial_balance: Option<f64>,
    pub overdraft_limit: Option<f64>,
}

pub async fn create_account_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(input): Json<CreateAccountInput>,
) -> ApiResult<Account> {
    if input.name.trim().is_empty() {
        return Err(api_error(StatusCode::BAD_REQUEST, "Nom du compte requis."));
    }
    let now = Utc::now().to_rfc3339();
    let conn = state
        .db
        .lock()
        .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "DB lock"))?;
    conn.execute(
        "INSERT INTO accounts (user_id, name, bank, account_type, currency, initial_balance, overdraft_limit, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            auth.user.id,
            input.name.trim(),
            input.bank.unwrap_or_default().trim(),
            input.account_type.unwrap_or_else(|| "checking".to_string()),
            input.currency.unwrap_or_else(|| "EUR".to_string()),
            input.initial_balance.unwrap_or(0.0),
            input.overdraft_limit.unwrap_or(0.0),
            now
        ],
    )
    .map_err(db_err)?;
    let id = conn.last_insert_rowid();
    let acc = conn
        .query_row(
            "SELECT id, user_id, name, bank, account_type, currency, initial_balance, overdraft_limit, created_at FROM accounts WHERE id = ?1",
            params![id],
            |r| {
                let ib: f64 = r.get(6)?;
                Ok(Account {
                    id: r.get(0)?,
                    user_id: r.get(1)?,
                    name: r.get(2)?,
                    bank: r.get(3)?,
                    account_type: r.get(4)?,
                    currency: r.get(5)?,
                    initial_balance: ib,
                    current_balance: ib,
                    overdraft_limit: r.get(7)?,
                    created_at: r.get(8)?,
                })
            },
        )
        .map_err(db_err)?;
    Ok(Json(acc))
}

pub async fn delete_account_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<i64>,
) -> ApiResult<serde_json::Value> {
    let conn = state
        .db
        .lock()
        .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "DB lock"))?;
    let changed = conn
        .execute(
            "DELETE FROM accounts WHERE id = ?1 AND user_id = ?2",
            params![id, auth.user.id],
        )
        .map_err(db_err)?;
    if changed == 0 {
        return Err(api_error(StatusCode::NOT_FOUND, "Compte introuvable."));
    }
    Ok(Json(json!({ "ok": true })))
}

#[derive(Debug, Deserialize)]
pub struct TxQuery {
    pub month: Option<String>,
    pub account_id: Option<i64>,
    pub category: Option<String>,
    pub tx_type: Option<String>,
    pub q: Option<String>,
}

pub async fn list_transactions_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(q): Query<TxQuery>,
) -> ApiResult<Vec<Transaction>> {
    let conn = state
        .db
        .lock()
        .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "DB lock"))?;
    let mut stmt = conn
        .prepare(
            "SELECT t.id, t.user_id, t.account_id, COALESCE(a.name, 'Compte'), t.tx_date, t.label,
                    t.merchant, t.category, t.tx_type, t.amount, t.is_recurring, t.notes, t.created_at
             FROM transactions t
             LEFT JOIN accounts a ON a.id = t.account_id
             WHERE t.user_id = ?1
             ORDER BY t.tx_date DESC, t.id DESC
             LIMIT 1000",
        )
        .map_err(db_err)?;

    let month_filter = q.month.unwrap_or_default();
    let cat_filter = q.category.unwrap_or_default();
    let type_filter = q.tx_type.unwrap_or_default();
    let search = q.q.unwrap_or_default().to_lowercase();

    let rows: Vec<Transaction> = stmt
        .query_map(params![auth.user.id], |r| {
            Ok(Transaction {
                id: r.get(0)?,
                user_id: r.get(1)?,
                account_id: r.get(2)?,
                account_name: r.get(3)?,
                tx_date: r.get(4)?,
                label: r.get(5)?,
                merchant: r.get(6)?,
                category: r.get(7)?,
                tx_type: r.get(8)?,
                amount: r.get(9)?,
                is_recurring: r.get::<_, i64>(10)? != 0,
                notes: r.get(11)?,
                created_at: r.get(12)?,
            })
        })
        .map_err(db_err)?
        .flatten()
        .filter(|t| {
            if !month_filter.is_empty() && !t.tx_date.starts_with(&month_filter) {
                return false;
            }
            if let Some(aid) = q.account_id {
                if t.account_id != aid {
                    return false;
                }
            }
            if !cat_filter.is_empty() && t.category != cat_filter {
                return false;
            }
            if !type_filter.is_empty() && t.tx_type != type_filter {
                return false;
            }
            if !search.is_empty()
                && !t.label.to_lowercase().contains(&search)
                && !t.merchant.to_lowercase().contains(&search)
                && !t.category.to_lowercase().contains(&search)
            {
                return false;
            }
            true
        })
        .collect();

    Ok(Json(rows))
}

#[derive(Debug, Deserialize)]
pub struct CreateTxInput {
    pub account_id: i64,
    pub tx_date: String,
    pub label: String,
    pub merchant: Option<String>,
    pub category: Option<String>,
    pub tx_type: Option<String>,
    pub amount: f64,
    pub is_recurring: Option<bool>,
    pub notes: Option<String>,
}

pub async fn create_transaction_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(input): Json<CreateTxInput>,
) -> ApiResult<Transaction> {
    if input.label.trim().is_empty() || input.amount <= 0.0 {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "Libellé et montant positif requis.",
        ));
    }
    let conn = state
        .db
        .lock()
        .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "DB lock"))?;

    let acc_name: String = conn
        .query_row(
            "SELECT name FROM accounts WHERE id = ?1 AND user_id = ?2",
            params![input.account_id, auth.user.id],
            |r| r.get(0),
        )
        .optional()
        .map_err(db_err)?
        .ok_or_else(|| api_error(StatusCode::BAD_REQUEST, "Compte invalide."))?;

    let (auto_cat, auto_type, auto_rec) = auto_categorize(&input.label, input.tx_type.as_deref());
    let category = input
        .category
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| auto_cat.to_string());
    let tx_type = input
        .tx_type
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| auto_type.to_string());
    let is_rec = input.is_recurring.unwrap_or(auto_rec);
    let now = Utc::now().to_rfc3339();

    conn.execute(
        "INSERT INTO transactions (user_id, account_id, tx_date, label, merchant, category, tx_type, amount, is_recurring, notes, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            auth.user.id,
            input.account_id,
            input.tx_date.trim(),
            input.label.trim(),
            input.merchant.unwrap_or_default().trim(),
            category,
            tx_type,
            input.amount,
            if is_rec { 1 } else { 0 },
            input.notes.unwrap_or_default().trim(),
            now
        ],
    )
    .map_err(db_err)?;
    let id = conn.last_insert_rowid();
    Ok(Json(Transaction {
        id,
        user_id: auth.user.id,
        account_id: input.account_id,
        account_name: acc_name,
        tx_date: input.tx_date,
        label: input.label,
        merchant: String::new(),
        category,
        tx_type,
        amount: input.amount,
        is_recurring: is_rec,
        notes: String::new(),
        created_at: now,
    }))
}

pub async fn delete_transaction_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<i64>,
) -> ApiResult<serde_json::Value> {
    let conn = state
        .db
        .lock()
        .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "DB lock"))?;
    let changed = conn
        .execute(
            "DELETE FROM transactions WHERE id = ?1 AND user_id = ?2",
            params![id, auth.user.id],
        )
        .map_err(db_err)?;
    if changed == 0 {
        return Err(api_error(StatusCode::NOT_FOUND, "Transaction introuvable."));
    }
    Ok(Json(json!({ "ok": true })))
}

pub async fn reclassify_transactions_handler(
    State(state): State<AppState>,
    auth: AuthUser,
) -> ApiResult<serde_json::Value> {
    let conn = state
        .db
        .lock()
        .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "DB lock"))?;
    let mut stmt = conn
        .prepare("SELECT id, label, tx_type FROM transactions WHERE user_id = ?1")
        .map_err(db_err)?;
    let rows: Vec<(i64, String, String)> = stmt
        .query_map(params![auth.user.id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .map_err(db_err)?
        .flatten()
        .collect();
    drop(stmt);

    let mut updated = 0usize;
    for (id, label, ttype) in rows {
        let hint = if ttype == "income" { "income" } else { "expense" };
        let (cat, new_type, is_rec) = auto_categorize(&label, Some(hint));
        conn.execute(
            "UPDATE transactions SET category = ?1, tx_type = ?2, is_recurring = ?3 WHERE id = ?4 AND user_id = ?5",
            params![cat, new_type, if is_rec { 1 } else { 0 }, id, auth.user.id],
        )
        .map_err(db_err)?;
        updated += 1;
    }
    Ok(Json(json!({ "ok": true, "updated": updated })))
}

pub async fn reset_transactions_handler(
    State(state): State<AppState>,
    auth: AuthUser,
) -> ApiResult<serde_json::Value> {
    let conn = state
        .db
        .lock()
        .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "DB lock"))?;
    let deleted = conn
        .execute("DELETE FROM transactions WHERE user_id = ?1", params![auth.user.id])
        .map_err(db_err)?;
    Ok(Json(json!({ "ok": true, "deleted": deleted })))
}

#[derive(Debug, Deserialize)]
pub struct ImportStatementInput {
    pub account_id: i64,
    pub raw_text: String,
    pub use_ai: Option<bool>,
}

fn insert_parsed_transactions(
    state: &AppState,
    user_id: i64,
    account_id: i64,
    rows: &[ParsedTx],
) -> Result<(usize, usize), (StatusCode, Json<serde_json::Value>)> {
    let now = Utc::now().to_rfc3339();
    let conn = state
        .db
        .lock()
        .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "DB lock"))?;
    let exists: Option<i64> = conn
        .query_row(
            "SELECT id FROM accounts WHERE id = ?1 AND user_id = ?2",
            params![account_id, user_id],
            |r| r.get(0),
        )
        .optional()
        .map_err(db_err)?;
    if exists.is_none() {
        return Err(api_error(StatusCode::BAD_REQUEST, "Compte invalide."));
    }

    let mut inserted = 0usize;
    let mut skipped = 0usize;
    for r in rows {
        let dup: Option<i64> = conn
            .query_row(
                "SELECT id FROM transactions
                 WHERE user_id = ?1 AND account_id = ?2 AND tx_date = ?3 AND label = ?4 AND ABS(amount - ?5) < 0.005 AND tx_type = ?6
                 LIMIT 1",
                params![user_id, account_id, r.tx_date, r.label, r.amount, r.tx_type],
                |row| row.get(0),
            )
            .optional()
            .map_err(db_err)?;
        if dup.is_some() {
            skipped += 1;
            continue;
        }
        conn.execute(
            "INSERT INTO transactions (user_id, account_id, tx_date, label, merchant, category, tx_type, amount, balance_delta, is_recurring, notes, created_at)
             VALUES (?1, ?2, ?3, ?4, '', ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                user_id,
                account_id,
                r.tx_date,
                r.label,
                r.category,
                r.tx_type,
                r.amount,
                r.balance_delta,
                if r.is_recurring { 1 } else { 0 },
                r.notes,
                now
            ],
        )
        .map_err(db_err)?;
        inserted += 1;
    }
    Ok((inserted, skipped))
}

pub async fn import_transactions_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(input): Json<ImportStatementInput>,
) -> ApiResult<serde_json::Value> {
    if input.raw_text.trim().is_empty() {
        return Err(api_error(StatusCode::BAD_REQUEST, "Texte ou CSV vide."));
    }
    let parsed_rows = parse_statement_text(&input.raw_text);
    if parsed_rows.is_empty() {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "Aucune ligne valide détectée. Format attendu : Date ; Libellé ; Montant (ou relevé SG / Revolut).",
        ));
    }
    let (inserted, skipped) =
        insert_parsed_transactions(&state, auth.user.id, input.account_id, &parsed_rows)?;
    Ok(Json(json!({
        "ok": true,
        "imported": inserted,
        "skipped": skipped,
        "used_ai": input.use_ai.unwrap_or(false)
    })))
}

pub async fn import_file_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    mut multipart: Multipart,
) -> ApiResult<serde_json::Value> {
    let mut account_id: Option<i64> = None;
    let mut file_name = String::new();
    let mut file_bytes: Vec<u8> = Vec::new();

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| api_error(StatusCode::BAD_REQUEST, format!("Erreur upload : {e}")))?
    {
        let name = field.name().unwrap_or("").to_string();
        if name == "account_id" {
            let txt = field.text().await.unwrap_or_default();
            account_id = txt.trim().parse::<i64>().ok();
        } else if name == "file" {
            file_name = field.file_name().unwrap_or("releve").to_string();
            file_bytes = field
                .bytes()
                .await
                .map_err(|e| api_error(StatusCode::BAD_REQUEST, format!("Lecture fichier : {e}")))?
                .to_vec();
        }
    }

    let aid = account_id.ok_or_else(|| api_error(StatusCode::BAD_REQUEST, "account_id manquant."))?;
    if file_bytes.is_empty() {
        return Err(api_error(StatusCode::BAD_REQUEST, "Fichier vide."));
    }

    let is_pdf = file_name.to_lowercase().ends_with(".pdf") || file_bytes.starts_with(b"%PDF");
    let text = if is_pdf {
        extract_pdf_layout_text(&file_bytes)
            .map_err(|e| api_error(StatusCode::BAD_REQUEST, e))?
    } else {
        String::from_utf8_lossy(&file_bytes).to_string()
    };

    let parsed_rows = parse_statement_text(&text);
    if parsed_rows.is_empty() {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "Aucune opération reconnue dans ce fichier. Formats supportés : Relevés PDF Société Générale, Relevés PDF Revolut EUR, CSV bancaires.",
        ));
    }

    let mut target_aid = aid;
    if let Ok(conn) = state.db.lock() {
        let bank_hint = if text.contains("Revolut") && text.contains("Transactions du compte") {
            Some("revolut")
        } else if text.contains("SOCIETE GENERALE") || text.contains("RELEVÉ DES OPÉRATIONS") {
            Some("générale")
        } else {
            None
        };
        if let Some(hint) = bank_hint {
            if let Ok(Some(matched_id)) = conn
                .query_row(
                    "SELECT id FROM accounts WHERE user_id = ?1 AND (LOWER(bank) LIKE ?2 OR LOWER(name) LIKE ?2) LIMIT 1",
                    params![auth.user.id, format!("%{hint}%")],
                    |r| r.get::<_, i64>(0),
                )
                .optional()
            {
                target_aid = matched_id;
            }
        }
    }

    let (inserted, skipped) = insert_parsed_transactions(&state, auth.user.id, target_aid, &parsed_rows)?;

    if let Some((closing_date, closing_balance)) = extract_sg_closing_balance(&text) {
        if let Ok(conn) = state.db.lock() {
            let max_tx_date: Option<String> = conn
                .query_row(
                    "SELECT MAX(tx_date) FROM transactions WHERE user_id = ?1 AND account_id = ?2",
                    params![auth.user.id, target_aid],
                    |r| r.get(0),
                )
                .ok()
                .flatten();
            let is_latest = max_tx_date
                .as_deref()
                .map(|m| closing_date.as_str() >= m)
                .unwrap_or(true);
            if is_latest {
                let sum_deltas: f64 = conn
                    .query_row(
                        "SELECT COALESCE(SUM(
                            COALESCE(
                                balance_delta,
                                CASE
                                    WHEN tx_type = 'income' THEN amount
                                    WHEN tx_type = 'expense' THEN -amount
                                    WHEN tx_type = 'transfer' AND (
                                        LOWER(label) LIKE '%vir inst re%' OR
                                        LOWER(label) LIKE '%vir recu%' OR
                                        LOWER(label) LIKE '%recharge%' OR
                                        LOWER(label) LIKE '%paiement reçu%'
                                    ) THEN amount
                                    WHEN tx_type = 'transfer' THEN -amount
                                    ELSE 0
                                END
                            )
                        ), 0.0) FROM transactions WHERE user_id = ?1 AND account_id = ?2",
                        params![auth.user.id, target_aid],
                        |r| r.get(0),
                    )
                    .unwrap_or(0.0);
                let new_init = ((closing_balance - sum_deltas) * 100.0).round() / 100.0;
                let _ = conn.execute(
                    "UPDATE accounts SET initial_balance = ?1 WHERE id = ?2 AND user_id = ?3",
                    params![new_init, target_aid, auth.user.id],
                );
            }
        }
    }

    Ok(Json(json!({
        "ok": true,
        "file": file_name,
        "account_id": target_aid,
        "detected": parsed_rows.len(),
        "imported": inserted,
        "skipped": skipped
    })))
}

#[derive(Debug, Deserialize)]
pub struct SummaryQuery {
    pub month: Option<String>,
}

pub async fn summary_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(q): Query<SummaryQuery>,
) -> ApiResult<serde_json::Value> {
    let month = q
        .month
        .filter(|m| !m.trim().is_empty())
        .unwrap_or_else(|| Utc::now().format("%Y-%m").to_string());

    let conn = state
        .db
        .lock()
        .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "DB lock"))?;

    let mut stmt = conn
        .prepare(
            "SELECT tx_date, label, category, tx_type, amount
             FROM transactions
             WHERE user_id = ?1 AND tx_date LIKE ?2",
        )
        .map_err(db_err)?;

    let like_pat = format!("{month}%");
    let mut income_total = 0.0;
    let mut expense_total = 0.0;
    let mut transfer_total = 0.0;
    let mut by_category: HashMap<String, f64> = HashMap::new();
    let mut by_day: HashMap<String, f64> = HashMap::new();

    let rows = stmt
        .query_map(params![auth.user.id, like_pat], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, f64>(4)?,
            ))
        })
        .map_err(db_err)?;

    for row in rows.flatten() {
        let (date, _label, cat, ttype, amt) = row;
        match ttype.as_str() {
            "income" => income_total += amt,
            "expense" => {
                expense_total += amt;
                *by_category.entry(cat).or_insert(0.0) += amt;
                *by_day.entry(date).or_insert(0.0) += amt;
            }
            "transfer" => transfer_total += amt,
            _ => {}
        }
    }

    let mut b_stmt = conn
        .prepare("SELECT id, user_id, category, monthly_limit FROM budgets WHERE user_id = ?1 ORDER BY category ASC")
        .map_err(db_err)?;
    let budgets: Vec<BudgetCategory> = b_stmt
        .query_map(params![auth.user.id], |r| {
            let cat: String = r.get(2)?;
            let spent = *by_category.get(&cat).unwrap_or(&0.0);
            Ok(BudgetCategory {
                id: r.get(0)?,
                user_id: r.get(1)?,
                category: cat,
                monthly_limit: r.get(3)?,
                spent: (spent * 100.0).round() / 100.0,
            })
        })
        .map_err(db_err)?
        .flatten()
        .collect();

    let recurring_total: f64 = ["Logement", "Énergie", "Assurances", "Télécom", "Abonnements"]
        .iter()
        .filter_map(|c| by_category.get(*c))
        .sum();
    let mut coach_tips: Vec<String> = Vec::new();
    if let Some(fees) = by_category.get("Frais bancaires") {
        if *fees > 15.0 {
            coach_tips.push(format!("Frais bancaires détectés ({fees:.2} €) — surveillez les dates de prélèvement pour éviter les commissions."));
        }
    }
    if let Some(bnpl) = by_category.get("Paiement 4X") {
        if *bnpl > 40.0 {
            coach_tips.push(format!("Paiement 4X cumulé ({bnpl:.2} €) — impacte le reste à vivre du début de mois."));
        }
    }
    if let Some(tnd) = by_category.get("Retraits Tunisie") {
        if *tnd > 250.0 {
            coach_tips.push(format!("Retraits DAB Tunisie ({tnd:.2} €) — regroupez vos retraits pour économiser les 13–15 TND de frais fixes."));
        }
    }

    let mut cat_vec: Vec<serde_json::Value> = by_category
        .into_iter()
        .map(|(k, v)| json!({ "category": k, "amount": (v * 100.0).round() / 100.0 }))
        .collect();
    cat_vec.sort_by(|a, b| {
        b["amount"]
            .as_f64()
            .unwrap_or(0.0)
            .partial_cmp(&a["amount"].as_f64().unwrap_or(0.0))
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let mut day_vec: Vec<serde_json::Value> = by_day
        .into_iter()
        .map(|(k, v)| json!({ "date": k, "amount": (v * 100.0).round() / 100.0 }))
        .collect();
    day_vec.sort_by(|a, b| a["date"].as_str().cmp(&b["date"].as_str()));

    Ok(Json(json!({
        "month": month,
        "income_total": (income_total * 100.0).round() / 100.0,
        "expense_total": (expense_total * 100.0).round() / 100.0,
        "transfer_total": (transfer_total * 100.0).round() / 100.0,
        "recurring_total": (recurring_total * 100.0).round() / 100.0,
        "net_cashflow": ((income_total - expense_total) * 100.0).round() / 100.0,
        "coach_tips": coach_tips,
        "by_category": cat_vec,
        "by_day": day_vec,
        "budgets": budgets
    })))
}

#[derive(Debug, Deserialize)]
pub struct UpsertBudgetInput {
    pub category: String,
    pub monthly_limit: f64,
}

pub async fn upsert_budget_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(input): Json<UpsertBudgetInput>,
) -> ApiResult<serde_json::Value> {
    if input.category.trim().is_empty() || input.monthly_limit < 0.0 {
        return Err(api_error(StatusCode::BAD_REQUEST, "Catégorie et plafond valides requis."));
    }
    let conn = state
        .db
        .lock()
        .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "DB lock"))?;
    conn.execute(
        "INSERT INTO budgets (user_id, category, monthly_limit) VALUES (?1, ?2, ?3)
         ON CONFLICT(user_id, category) DO UPDATE SET monthly_limit = excluded.monthly_limit",
        params![auth.user.id, input.category.trim(), input.monthly_limit],
    )
    .map_err(db_err)?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Debug, Deserialize)]
pub struct AiAnalyzeInput {
    pub month: Option<String>,
}

pub async fn ai_analyze_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(input): Json<AiAnalyzeInput>,
) -> ApiResult<AiInsightReport> {
    let month = input
        .month
        .filter(|m| !m.trim().is_empty())
        .unwrap_or_else(|| Utc::now().format("%Y-%m").to_string());

    let (income, expense, cat_summary, tx_sample) = {
        let conn = state
            .db
            .lock()
            .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "DB lock"))?;
        let like_pat = format!("{month}%");
        let mut stmt = conn
            .prepare(
                "SELECT tx_date, label, category, tx_type, amount FROM transactions
                 WHERE user_id = ?1 AND tx_date LIKE ?2 ORDER BY amount DESC",
            )
            .map_err(db_err)?;
        let mut inc = 0.0;
        let mut exp = 0.0;
        let mut cats: HashMap<String, f64> = HashMap::new();
        let mut top_txs = Vec::new();
        let rows = stmt
            .query_map(params![auth.user.id, like_pat], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, f64>(4)?,
                ))
            })
            .map_err(db_err)?;
        for r in rows.flatten() {
            if r.3 == "income" {
                inc += r.4;
            } else if r.3 == "expense" {
                exp += r.4;
                *cats.entry(r.2.clone()).or_insert(0.0) += r.4;
                if top_txs.len() < 25 {
                    top_txs.push(format!("{} | {} | {} | {:.2}€", r.0, r.2, r.1, r.4));
                }
            }
        }
        (inc, exp, cats, top_txs)
    };

    let sync_cfg = resolve_ecosystem_config(&state, false).await;
    let prompt = format!(
        "Analyse financière pour le mois {month}.\nRevenus totaux: {income:.2} €\nDépenses totales (hors transferts internes): {expense:.2} €\nSolde net: {:.2} €\n\nRépartition par catégorie:\n{}\n\nTop transactions:\n{}\n\nRéponds STRICTEMENT en JSON valide avec les clés: score (entier 0-100), summary (string en français), strengths (array de strings), alerts (array de strings), recommendations (array de strings), savings_potential_eur (nombre).",
        income - expense,
        serde_json::to_string_pretty(&cat_summary).unwrap_or_default(),
        tx_sample.join("\n")
    );

    let sys = "Tu es SmartBudget IA, analyste financier personnel de l'écosystème oussamma.tn. Sois précis, chiffré, bienveillant et orienté action.";
    let (score, summary, report_json, used_llm) = if sync_cfg.ai_config.enabled {
        match call_llm(&state.http_client, &sync_cfg.ai_config, sys, &prompt).await {
            Ok(raw) => {
                if let Some(val) = extract_json(&raw) {
                    let sc = val["score"].as_i64().unwrap_or(72);
                    let sum = val["summary"]
                        .as_str()
                        .unwrap_or("Analyse IA terminée.")
                        .to_string();
                    (sc, sum, val, true)
                } else {
                    (72, raw.clone(), json!({ "raw": raw }), true)
                }
            }
            Err(e) => {
                let fallback = build_deterministic_report(income, expense, &cat_summary, Some(&e));
                (
                    fallback["score"].as_i64().unwrap_or(65),
                    fallback["summary"].as_str().unwrap_or("").to_string(),
                    fallback,
                    false,
                )
            }
        }
    } else {
        let fallback = build_deterministic_report(income, expense, &cat_summary, None);
        (
            fallback["score"].as_i64().unwrap_or(65),
            fallback["summary"].as_str().unwrap_or("").to_string(),
            fallback,
            false,
        )
    };

    let now = Utc::now().to_rfc3339();
    let mut final_json = report_json;
    if let Some(obj) = final_json.as_object_mut() {
        obj.insert("used_ai".to_string(), json!(used_llm));
        obj.insert("ai_provider".to_string(), json!(sync_cfg.ai_config.provider));
    }

    let id = {
        let conn = state
            .db
            .lock()
            .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "DB lock"))?;
        conn.execute(
            "INSERT INTO ai_reports (user_id, month, score, summary, report_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                auth.user.id,
                month,
                score,
                summary,
                serde_json::to_string(&final_json).unwrap_or_else(|_| "{}".to_string()),
                now
            ],
        )
        .map_err(db_err)?;
        conn.last_insert_rowid()
    };

    Ok(Json(AiInsightReport {
        id,
        user_id: auth.user.id,
        month,
        score,
        summary,
        report_json: final_json,
        created_at: now,
    }))
}

fn build_deterministic_report(
    income: f64,
    expense: f64,
    cats: &HashMap<String, f64>,
    err_note: Option<&str>,
) -> serde_json::Value {
    let net = income - expense;
    let score = if income <= 0.0 && expense <= 0.0 {
        75
    } else if net >= income * 0.15 {
        86
    } else if net > 0.0 {
        72
    } else {
        48
    };
    let mut alerts = Vec::new();
    if let Some(fees) = cats.get("Frais bancaires") {
        if *fees > 15.0 {
            alerts.push(format!("Frais bancaires élevés ({fees:.2} €) : surveillez le découvert."));
        }
    }
    if let Some(bnpl) = cats.get("Paiement 4X") {
        if *bnpl > 50.0 {
            alerts.push(format!("Échéances Paiement 4X cumulées ({bnpl:.2} €) : risque de tension en début de mois."));
        }
    }
    if let Some(tnd) = cats.get("Retraits Tunisie") {
        if *tnd > 300.0 {
            alerts.push(format!("Retraits DAB Tunisie importants ({tnd:.2} €) : regroupez les retraits pour limiter les frais fixes de 13-15 TND."));
        }
    }
    if let Some(e) = err_note {
        alerts.push(format!("IA distante indisponible ({e}), analyse locale appliquée."));
    }
    json!({
        "score": score,
        "summary": format!("Revenus: {income:.2} €, Dépenses: {expense:.2} €, Solde net: {net:.2} €."),
        "strengths": if net >= 0.0 { vec!["Cashflow mensuel positif."] } else { vec!["Suivi centralisé des comptes actif."] },
        "alerts": alerts,
        "recommendations": [
            "Attendez le 15 du mois avant d'alimenter Revolut pour éviter le découvert SG.",
            "Plafonnez les dépenses variables par catégorie dans l'onglet Budgets."
        ],
        "savings_potential_eur": (expense * 0.10 * 100.0).round() / 100.0
    })
}

pub async fn list_ai_reports_handler(
    State(state): State<AppState>,
    auth: AuthUser,
) -> ApiResult<Vec<AiInsightReport>> {
    let conn = state
        .db
        .lock()
        .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "DB lock"))?;
    let mut stmt = conn
        .prepare(
            "SELECT id, user_id, month, score, summary, report_json, created_at
             FROM ai_reports WHERE user_id = ?1 ORDER BY id DESC LIMIT 20",
        )
        .map_err(db_err)?;
    let list = stmt
        .query_map(params![auth.user.id], |r| {
            let raw: String = r.get(5)?;
            let parsed = serde_json::from_str(&raw).unwrap_or(json!({}));
            Ok(AiInsightReport {
                id: r.get(0)?,
                user_id: r.get(1)?,
                month: r.get(2)?,
                score: r.get(3)?,
                summary: r.get(4)?,
                report_json: parsed,
                created_at: r.get(6)?,
            })
        })
        .map_err(db_err)?
        .flatten()
        .collect();
    Ok(Json(list))
}

pub async fn list_chat_handler(
    State(state): State<AppState>,
    auth: AuthUser,
) -> ApiResult<Vec<serde_json::Value>> {
    let conn = state
        .db
        .lock()
        .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "DB lock"))?;
    let mut stmt = conn
        .prepare(
            "SELECT id, role, content, actions_json, created_at FROM ai_chat_messages WHERE user_id = ?1 ORDER BY id ASC LIMIT 60",
        )
        .map_err(db_err)?;
    let rows = stmt
        .query_map(params![auth.user.id], |r| {
            let actions_str: String = r.get(3)?;
            let actions: serde_json::Value =
                serde_json::from_str(&actions_str).unwrap_or_else(|_| json!([]));
            Ok(json!({
                "id": r.get::<_, i64>(0)?,
                "role": r.get::<_, String>(1)?,
                "content": r.get::<_, String>(2)?,
                "actions": actions,
                "created_at": r.get::<_, String>(4)?,
            }))
        })
        .map_err(db_err)?
        .flatten()
        .collect();
    Ok(Json(rows))
}

#[derive(Debug, Deserialize)]
pub struct ChatInput {
    pub message: String,
    pub month: Option<String>,
}

pub async fn chat_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(input): Json<ChatInput>,
) -> ApiResult<serde_json::Value> {
    if input.message.trim().is_empty() {
        return Err(api_error(StatusCode::BAD_REQUEST, "Message vide."));
    }
    let month = input
        .month
        .filter(|m| !m.trim().is_empty())
        .unwrap_or_else(|| Utc::now().format("%Y-%m").to_string());

    let context = {
        let conn = state
            .db
            .lock()
            .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "DB lock"))?;
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO ai_chat_messages (user_id, role, content, created_at) VALUES (?1, 'user', ?2, ?3)",
            params![auth.user.id, input.message.trim(), now],
        )
        .map_err(db_err)?;

        let like_pat = format!("{month}%");
        let mut stmt = conn
            .prepare(
                "SELECT tx_date, label, category, tx_type, amount FROM transactions
                 WHERE user_id = ?1 AND tx_date LIKE ?2 ORDER BY tx_date DESC LIMIT 40",
            )
            .map_err(db_err)?;
        let lines: Vec<String> = stmt
            .query_map(params![auth.user.id, like_pat], |r| {
                Ok(format!(
                    "{} | {} | {} | {} | {:.2}€",
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, f64>(4)?
                ))
            })
            .map_err(db_err)?
            .flatten()
            .collect();
        lines.join("\n")
    };

    let sync_cfg = resolve_ecosystem_config(&state, false).await;
    let sys = "Tu es SmartBudget IA, conseiller financier personnel connecté à oussamma.tn. Réponds en français de façon claire, chiffrée et concise en t'appuyant sur les transactions de l'utilisateur.";
    let user_prompt = format!(
        "Contexte transactions ({month}):\n{}\n\nQuestion utilisateur: {}",
        if context.is_empty() {
            "Aucune transaction enregistrée pour ce mois."
        } else {
            &context
        },
        input.message.trim()
    );

    let reply = if sync_cfg.ai_config.enabled {
        call_llm(&state.http_client, &sync_cfg.ai_config, sys, &user_prompt)
            .await
            .unwrap_or_else(|e| format!("IA temporairement indisponible ({e})."))
    } else {
        "L'IA oussamma.tn n'est pas encore synchronisée. Configurez `OUSSAMMA_SYNC_CLIENT_ID` / `OUSSAMMA_SYNC_CLIENT_SECRET` (ou une clé fallback dans Admin) pour activer le conseiller IA en direct.".to_string()
    };

    let now = Utc::now().to_rfc3339();
    {
        let conn = state
            .db
            .lock()
            .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "DB lock"))?;
        conn.execute(
            "INSERT INTO ai_chat_messages (user_id, role, content, created_at) VALUES (?1, 'assistant', ?2, ?3)",
            params![auth.user.id, reply, now],
        )
        .map_err(db_err)?;
    }

    Ok(Json(json!({ "reply": reply, "ai_enabled": sync_cfg.ai_config.enabled })))
}
