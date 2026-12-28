use axum::{
    extract::{Multipart, Query, State},
    http::StatusCode,
    Json,
};
use base64::Engine;
use chrono::Utc;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{
    auth::{api_error, db_err, ApiResult, AuthUser},
    budget::auto_categorize,
    db::AppState,
    importer::{extract_pdf_layout_text, parse_statement_text, ParsedTx},
    llm::{call_llm, call_llm_with_image, extract_json},
    sync::resolve_ecosystem_config,
};

#[derive(Debug, Deserialize)]
pub struct AgentChatInput {
    pub message: String,
    pub month: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecutedAction {
    pub action: String,
    pub summary: String,
    pub ok: bool,
}

#[derive(Debug, Deserialize)]
pub struct AlertsQuery {
    pub month: Option<String>,
}

fn ensure_user_default_account(conn: &rusqlite::Connection, user_id: i64) -> Result<i64, String> {
    if let Ok(Some(id)) = conn
        .query_row(
            "SELECT id FROM accounts WHERE user_id = ?1 ORDER BY id ASC LIMIT 1",
            params![user_id],
            |r| r.get::<_, i64>(0),
        )
        .optional()
    {
        return Ok(id);
    }
    let now = Utc::now().to_rfc3339();
    conn.execute(
        "INSERT INTO accounts (user_id, name, bank, account_type, currency, initial_balance, overdraft_limit, created_at)
         VALUES (?1, 'Compte Principal', 'Banque', 'checking', 'EUR', 0.0, 500.0, ?2)",
        params![user_id, now],
    )
    .map_err(|e| e.to_string())?;
    Ok(conn.last_insert_rowid())
}

fn parse_natural_command(msg: &str, today: &str) -> Option<(String, Vec<serde_json::Value>)> {
    let trimmed = msg.trim();
    let low = trimmed.to_lowercase();

    // Budget command: e.g. "budget courses 400" or "fixe un budget de 350€ pour alimentation"
    if low.contains("budget") {
        let mut amount: Option<f64> = None;
        for token in trimmed.split(|c: char| !c.is_ascii_digit() && c != '.' && c != ',') {
            let norm = token.replace(',', ".");
            if let Ok(v) = norm.parse::<f64>() {
                if v > 0.0 && v <= 100_000.0 {
                    amount = Some(v);
                    break;
                }
            }
        }
        if let Some(limit) = amount {
            let (cat, _, _) = auto_categorize(trimmed, None);
            let final_cat = if cat == "Divers" {
                if low.contains("alimentation") || low.contains("courses") || low.contains("bouffe") {
                    "Courses"
                } else if low.contains("resto") || low.contains("restaurant") {
                    "Restauration"
                } else if low.contains("logement") || low.contains("loyer") {
                    "Logement"
                } else if low.contains("transport") || low.contains("essence") {
                    "Transport"
                } else if low.contains("loisir") || low.contains("sport") {
                    "Sport & Loisirs"
                } else {
                    "Divers"
                }
            } else {
                cat
            };
            return Some((
                format!("Budget mensuel pour **{final_cat}** défini à **{limit:.2} €**."),
                vec![json!({
                    "type": "set_budget",
                    "category": final_cat,
                    "monthly_limit": limit
                })],
            ));
        }
    }

    // Expense/income command: find first monetary number in message
    let mut found_amount: Option<f64> = None;
    for raw_tok in trimmed.split_whitespace() {
        let cleaned = raw_tok
            .trim_matches(|c: char| !c.is_ascii_digit() && c != '.' && c != ',' && c != '+' && c != '-');
        let norm = cleaned.trim_start_matches(['+', '-']).replace(',', ".");
        if norm.is_empty() {
            continue;
        }
        if let Ok(v) = norm.parse::<f64>() {
            if v > 0.0 && v < 1_000_000.0 {
                found_amount = Some((v * 100.0).round() / 100.0);
                break;
            }
        }
    }

    if let Some(amt) = found_amount {
        let is_income = low.contains("salaire")
            || low.contains("reçu")
            || low.contains("recu")
            || low.contains("revenu")
            || low.contains("remboursement")
            || trimmed.contains('+');
        let tx_type = if is_income { "income" } else { "expense" };
        let (cat, auto_type, is_rec) = auto_categorize(trimmed, Some(tx_type));
        let final_type = if is_income { "income" } else { auto_type };
        let label = trimmed
            .chars()
            .take(80)
            .collect::<String>();
        return Some((
            format!(
                "Transaction enregistrée : **{}** ({cat}) pour **{amt:.2} €** le {today}.",
                if final_type == "income" { "Revenu" } else { "Dépense" }
            ),
            vec![json!({
                "type": "add_transaction",
                "tx_date": today,
                "label": label,
                "merchant": "",
                "category": cat,
                "tx_type": final_type,
                "amount": amt,
                "is_recurring": is_rec
            })],
        ));
    }

    None
}

fn execute_agent_actions(
    conn: &rusqlite::Connection,
    user_id: i64,
    actions: &[serde_json::Value],
    today: &str,
) -> Vec<ExecutedAction> {
    let mut results = Vec::new();
    let default_aid = match ensure_user_default_account(conn, user_id) {
        Ok(id) => id,
        Err(e) => {
            results.push(ExecutedAction {
                action: "account".to_string(),
                summary: format!("Erreur compte par défaut : {e}"),
                ok: false,
            });
            return results;
        }
    };
    let now = Utc::now().to_rfc3339();

    for act in actions {
        let kind = act["type"].as_str().unwrap_or("");
        match kind {
            "add_transaction" => {
                let amount = act["amount"].as_f64().unwrap_or(0.0).abs();
                if amount <= 0.0 || amount > 500_000.0 {
                    results.push(ExecutedAction {
                        action: "add_transaction".to_string(),
                        summary: "Montant invalide ignoré".to_string(),
                        ok: false,
                    });
                    continue;
                }
                let tx_date = act["tx_date"]
                    .as_str()
                    .filter(|s| s.len() >= 10)
                    .unwrap_or(today);
                let label = act["label"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Opération IA");
                let merchant = act["merchant"].as_str().unwrap_or("").trim();
                let requested_type = act["tx_type"].as_str().unwrap_or("expense");
                let tx_type = match requested_type {
                    "income" | "expense" | "transfer" => requested_type,
                    _ => "expense",
                };
                let category = act["category"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| auto_categorize(label, Some(tx_type)).0);
                let is_recurring = if act["is_recurring"].as_bool().unwrap_or(false) {
                    1
                } else {
                    0
                };

                let aid = if let Some(req_aid) = act["account_id"].as_i64() {
                    let owned: Option<i64> = conn
                        .query_row(
                            "SELECT id FROM accounts WHERE id = ?1 AND user_id = ?2",
                            params![req_aid, user_id],
                            |r| r.get(0),
                        )
                        .optional()
                        .unwrap_or(None);
                    owned.unwrap_or(default_aid)
                } else {
                    default_aid
                };

                match conn.execute(
                    "INSERT INTO transactions (user_id, account_id, tx_date, label, merchant, category, tx_type, amount, is_recurring, notes, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'Ajouté par Agent IA', ?10)",
                    params![user_id, aid, tx_date, label, merchant, category, tx_type, amount, is_recurring, now],
                ) {
                    Ok(_) => results.push(ExecutedAction {
                        action: "add_transaction".to_string(),
                        summary: format!("{tx_type}: {label} ({category}) — {amount:.2} €"),
                        ok: true,
                    }),
                    Err(e) => results.push(ExecutedAction {
                        action: "add_transaction".to_string(),
                        summary: format!("Erreur ajout : {e}"),
                        ok: false,
                    }),
                }
            }
            "set_budget" => {
                let category = act["category"].as_str().unwrap_or("").trim();
                let limit = act["monthly_limit"].as_f64().unwrap_or(-1.0);
                if category.is_empty() || limit < 0.0 {
                    continue;
                }
                match conn.execute(
                    "INSERT INTO budgets (user_id, category, monthly_limit) VALUES (?1, ?2, ?3)
                     ON CONFLICT(user_id, category) DO UPDATE SET monthly_limit = excluded.monthly_limit",
                    params![user_id, category, limit],
                ) {
                    Ok(_) => results.push(ExecutedAction {
                        action: "set_budget".to_string(),
                        summary: format!("Budget {category} fixé à {limit:.2} €/mois"),
                        ok: true,
                    }),
                    Err(e) => results.push(ExecutedAction {
                        action: "set_budget".to_string(),
                        summary: format!("Erreur budget : {e}"),
                        ok: false,
                    }),
                }
            }
            "recategorize_transaction" => {
                let tx_id = act["transaction_id"].as_i64().unwrap_or(0);
                let category = act["category"].as_str().unwrap_or("").trim();
                if tx_id <= 0 || category.is_empty() {
                    continue;
                }
                match conn.execute(
                    "UPDATE transactions SET category = ?1 WHERE id = ?2 AND user_id = ?3",
                    params![category, tx_id, user_id],
                ) {
                    Ok(n) if n > 0 => results.push(ExecutedAction {
                        action: "recategorize_transaction".to_string(),
                        summary: format!("Transaction #{tx_id} → {category}"),
                        ok: true,
                    }),
                    _ => {}
                }
            }
            "delete_transaction" => {
                let tx_id = act["transaction_id"].as_i64().unwrap_or(0);
                if tx_id <= 0 {
                    continue;
                }
                match conn.execute(
                    "DELETE FROM transactions WHERE id = ?1 AND user_id = ?2",
                    params![tx_id, user_id],
                ) {
                    Ok(n) if n > 0 => results.push(ExecutedAction {
                        action: "delete_transaction".to_string(),
                        summary: format!("Transaction #{tx_id} supprimée"),
                        ok: true,
                    }),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    results
}

pub async fn agent_chat_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(input): Json<AgentChatInput>,
) -> ApiResult<serde_json::Value> {
    if input.message.trim().is_empty() {
        return Err(api_error(StatusCode::BAD_REQUEST, "Message vide."));
    }
    let today = Utc::now().format("%Y-%m-%d").to_string();
    let month = input
        .month
        .filter(|m| !m.trim().is_empty())
        .unwrap_or_else(|| Utc::now().format("%Y-%m").to_string());

    let (accounts_ctx, tx_ctx, budgets_ctx, income_sum, expense_sum) = {
        let conn = state
            .db
            .lock()
            .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "DB lock"))?;
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO ai_chat_messages (user_id, role, content, actions_json, created_at) VALUES (?1, 'user', ?2, '[]', ?3)",
            params![auth.user.id, input.message.trim(), now],
        )
        .map_err(db_err)?;

        let mut acc_stmt = conn
            .prepare("SELECT id, name, bank, initial_balance FROM accounts WHERE user_id = ?1 ORDER BY id ASC")
            .map_err(db_err)?;
        let accounts: Vec<String> = acc_stmt
            .query_map(params![auth.user.id], |r| {
                Ok(format!(
                    "id={} | {} ({}) | solde_init={:.2}€",
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, f64>(3)?
                ))
            })
            .map_err(db_err)?
            .flatten()
            .collect();

        let like_pat = format!("{month}%");
        let mut tx_stmt = conn
            .prepare(
                "SELECT id, tx_date, label, category, tx_type, amount FROM transactions
                 WHERE user_id = ?1 AND tx_date LIKE ?2 ORDER BY tx_date DESC, id DESC LIMIT 35",
            )
            .map_err(db_err)?;
        let mut inc = 0.0;
        let mut exp = 0.0;
        let mut txs = Vec::new();
        let rows = tx_stmt
            .query_map(params![auth.user.id, like_pat], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, f64>(5)?,
                ))
            })
            .map_err(db_err)?;
        for (id, d, lbl, cat, tt, amt) in rows.flatten() {
            if tt == "income" {
                inc += amt;
            } else if tt == "expense" {
                exp += amt;
            }
            txs.push(format!("#{id} | {d} | {tt} | {cat} | {lbl} | {amt:.2}€"));
        }

        let mut b_stmt = conn
            .prepare("SELECT category, monthly_limit FROM budgets WHERE user_id = ?1")
            .map_err(db_err)?;
        let budgets: Vec<String> = b_stmt
            .query_map(params![auth.user.id], |r| {
                Ok(format!("{}: {:.2}€/mois", r.get::<_, String>(0)?, r.get::<_, f64>(1)?))
            })
            .map_err(db_err)?
            .flatten()
            .collect();

        (accounts.join("\n"), txs.join("\n"), budgets.join(", "), inc, exp)
    };

    let sync_cfg = resolve_ecosystem_config(&state, false).await;

    let sys = r#"Tu es l'Agent IA Budget de l'écosystème oussamma.tn.
Tu aides l'utilisateur à gérer ses dépenses, ses revenus, ses budgets mensuels et à économiser.
Date du jour: "#.to_string()
        + &today
        + r#"

Catégories valides: Logement, Énergie, Assurances, Télécom, Courses, Restauration, Transport, Retraits Tunisie, Retraits DAB, Sport & Loisirs, Abonnements, Paiement 4X, Frais bancaires, Salaire, Remboursements & Revenus, Transfert interne, Divers.

Réponds STRICTEMENT en JSON valide (sans texte hors du JSON) avec ce format:
{
  "reply": "Ta réponse claire, chiffrée et concise en français",
  "actions": [
    {
      "type": "add_transaction",
      "tx_date": "YYYY-MM-DD",
      "label": "Libellé court",
      "merchant": "Commerçant",
      "category": "Catégorie valide",
      "tx_type": "expense",
      "amount": 12.50,
      "is_recurring": false
    }
  ]
}

Actions autorisées dans "actions" (laisse [] si aucune modification en base n'est demandée):
- add_transaction (tx_type: "expense" | "income" | "transfer", amount > 0)
- set_budget (category, monthly_limit)
- recategorize_transaction (transaction_id, category)
- delete_transaction (transaction_id)

Règle absolue: N'invente jamais de transactions dans tes analyses. Exécute une action uniquement quand l'utilisateur demande d'ajouter, modifier, supprimer ou fixer un budget."#;

    let user_prompt = format!(
        "Comptes:\n{}\n\nRésumé {month}: Revenus={income_sum:.2}€, Dépenses={expense_sum:.2}€, Solde net={:.2}€\nBudgets configurés: {}\n\nDernières transactions ({month}):\n{}\n\nDemande utilisateur: {}",
        if accounts_ctx.is_empty() { "Aucun compte (un compte principal sera créé si besoin)." } else { &accounts_ctx },
        income_sum - expense_sum,
        if budgets_ctx.is_empty() { "Aucun" } else { &budgets_ctx },
        if tx_ctx.is_empty() { "Aucune transaction ce mois-ci." } else { &tx_ctx },
        input.message.trim()
    );

    let (reply_text, planned_actions) = if sync_cfg.ai_config.enabled {
        match call_llm(&state.http_client, &sync_cfg.ai_config, &sys, &user_prompt).await {
            Ok(raw) => {
                if let Some(parsed) = extract_json(&raw) {
                    let r = parsed["reply"]
                        .as_str()
                        .unwrap_or("Action effectuée.")
                        .to_string();
                    let acts = parsed["actions"].as_array().cloned().unwrap_or_default();
                    (r, acts)
                } else {
                    (raw, Vec::new())
                }
            }
            Err(e) => {
                if let Some((r, acts)) = parse_natural_command(&input.message, &today) {
                    (format!("{r}\n\n*(Mode hors-ligne : {e})*"), acts)
                } else {
                    (format!("IA oussamma.tn temporairement indisponible ({e})."), Vec::new())
                }
            }
        }
    } else if let Some((r, acts)) = parse_natural_command(&input.message, &today) {
        (
            format!("{r}\n\n*(Saisie rapide locale — synchro IA oussamma.tn : {})*", sync_cfg.source),
            acts,
        )
    } else {
        (
            format!(
                "L'IA oussamma.tn n'est pas encore active ({}).\nVous pouvez tout de même saisir une dépense ou un budget directement (ex: « Dépense 24,50€ Carrefour » ou « Budget Courses 400€ »), ou activer le Client Sync Super-Admin.",
                sync_cfg.source
            ),
            Vec::new(),
        )
    };

    let executed = {
        let conn = state
            .db
            .lock()
            .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "DB lock"))?;
        let ex = execute_agent_actions(&conn, auth.user.id, &planned_actions, &today);
        let ex_json = serde_json::to_string(&ex).unwrap_or_else(|_| "[]".to_string());
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO ai_chat_messages (user_id, role, content, actions_json, created_at) VALUES (?1, 'assistant', ?2, ?3, ?4)",
            params![auth.user.id, reply_text, ex_json, now],
        )
        .map_err(db_err)?;
        ex
    };

    Ok(Json(json!({
        "reply": reply_text,
        "actions_taken": executed,
        "ai_enabled": sync_cfg.ai_config.enabled,
        "ai_provider": sync_cfg.ai_config.provider,
        "ai_model": sync_cfg.ai_config.model,
        "ecosystem_source": sync_cfg.source
    })))
}

pub async fn agent_clear_chat_handler(
    State(state): State<AppState>,
    auth: AuthUser,
) -> ApiResult<serde_json::Value> {
    let conn = state
        .db
        .lock()
        .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "DB lock"))?;
    conn.execute(
        "DELETE FROM ai_chat_messages WHERE user_id = ?1",
        params![auth.user.id],
    )
    .map_err(db_err)?;
    Ok(Json(json!({ "ok": true })))
}

pub async fn agent_alerts_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(q): Query<AlertsQuery>,
) -> ApiResult<serde_json::Value> {
    let month = q
        .month
        .filter(|m| !m.trim().is_empty())
        .unwrap_or_else(|| Utc::now().format("%Y-%m").to_string());

    let conn = state
        .db
        .lock()
        .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "DB lock"))?;

    let like_pat = format!("{month}%");
    let mut stmt = conn
        .prepare(
            "SELECT category, tx_type, amount FROM transactions WHERE user_id = ?1 AND tx_date LIKE ?2",
        )
        .map_err(db_err)?;
    let mut income = 0.0;
    let mut expense = 0.0;
    let mut by_cat: std::collections::HashMap<String, f64> = std::collections::HashMap::new();
    let rows = stmt
        .query_map(params![auth.user.id, like_pat], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, f64>(2)?,
            ))
        })
        .map_err(db_err)?;
    for (cat, tt, amt) in rows.flatten() {
        if tt == "income" {
            income += amt;
        } else if tt == "expense" {
            expense += amt;
            *by_cat.entry(cat).or_insert(0.0) += amt;
        }
    }

    let mut alerts: Vec<serde_json::Value> = Vec::new();
    let mut b_stmt = conn
        .prepare("SELECT category, monthly_limit FROM budgets WHERE user_id = ?1")
        .map_err(db_err)?;
    let b_rows = b_stmt
        .query_map(params![auth.user.id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?))
        })
        .map_err(db_err)?;
    for (cat, limit) in b_rows.flatten() {
        if limit <= 0.0 {
            continue;
        }
        let spent = *by_cat.get(&cat).unwrap_or(&0.0);
        let pct = (spent / limit) * 100.0;
        if pct >= 100.0 {
            alerts.push(json!({
                "level": "danger",
                "title": format!("Budget {cat} dépassé"),
                "detail": format!("{spent:.2} € dépensés sur {limit:.2} € ({pct:.0}%).")
            }));
        } else if pct >= 80.0 {
            alerts.push(json!({
                "level": "warning",
                "title": format!("Budget {cat} à {pct:.0}%"),
                "detail": format!("Reste {:.2} € avant le plafond de {limit:.2} €.", limit - spent)
            }));
        }
    }

    if let Some(fees) = by_cat.get("Frais bancaires") {
        if *fees > 10.0 {
            alerts.push(json!({
                "level": "warning",
                "title": "Frais bancaires élevés",
                "detail": format!("{fees:.2} € de frais ce mois-ci. Vérifiez les dates de prélèvement.")
            }));
        }
    }
    if let Some(bnpl) = by_cat.get("Paiement 4X") {
        if *bnpl > 40.0 {
            alerts.push(json!({
                "level": "warning",
                "title": "Cumul Paiement 4X",
                "detail": format!("{bnpl:.2} € engagés en paiements fractionnés ce mois-ci.")
            }));
        }
    }
    if expense > income && (income > 0.0 || expense > 0.0) {
        alerts.push(json!({
            "level": "danger",
            "title": "Balance mensuelle négative",
            "detail": format!("Dépenses ({expense:.2} €) supérieures aux revenus ({income:.2} €).")
        }));
    } else if income > 0.0 {
        let rate = ((income - expense) / income) * 100.0;
        if rate >= 15.0 {
            alerts.push(json!({
                "level": "info",
                "title": format!("Bonne capacité d'épargne ({rate:.0}%)"),
                "detail": format!("Vous mettez {:.2} € de côté sur {month}.", income - expense)
            }));
        }
    }

    Ok(Json(json!({
        "month": month,
        "alerts": alerts
    })))
}

pub async fn parse_receipt_handler(
    State(state): State<AppState>,
    auth: AuthUser,
    mut multipart: Multipart,
) -> ApiResult<serde_json::Value> {
    let mut account_id: Option<i64> = None;
    let mut raw_text = String::new();
    let mut auto_save = true;
    let mut file_name = String::new();
    let mut file_bytes: Vec<u8> = Vec::new();
    let mut content_type = String::new();

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| api_error(StatusCode::BAD_REQUEST, format!("Erreur upload : {e}")))?
    {
        let name = field.name().unwrap_or("").to_string();
        if name == "account_id" {
            account_id = field.text().await.unwrap_or_default().trim().parse::<i64>().ok();
        } else if name == "raw_text" {
            raw_text = field.text().await.unwrap_or_default();
        } else if name == "auto_save" {
            let v = field.text().await.unwrap_or_default();
            auto_save = v != "false" && v != "0";
        } else if name == "file" {
            file_name = field.file_name().unwrap_or("ticket").to_string();
            content_type = field.content_type().unwrap_or("").to_string();
            file_bytes = field
                .bytes()
                .await
                .map_err(|e| api_error(StatusCode::BAD_REQUEST, format!("Lecture fichier : {e}")))?
                .to_vec();
        }
    }

    if file_bytes.is_empty() && raw_text.trim().is_empty() {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "Envoyez une image de ticket, un relevé PDF/CSV ou du texte.",
        ));
    }

    let today = Utc::now().format("%Y-%m-%d").to_string();
    let sync_cfg = resolve_ecosystem_config(&state, false).await;
    let low_name = file_name.to_lowercase();
    let is_image = content_type.starts_with("image/")
        || low_name.ends_with(".png")
        || low_name.ends_with(".jpg")
        || low_name.ends_with(".jpeg")
        || low_name.ends_with(".webp");

    let mut extracted_items: Vec<ParsedTx> = Vec::new();
    let mut source_kind = "text";

    if is_image && !file_bytes.is_empty() {
        source_kind = "vision_ticket";
        let mime = if low_name.ends_with(".png") || content_type.contains("png") {
            "image/png"
        } else if low_name.ends_with(".webp") || content_type.contains("webp") {
            "image/webp"
        } else {
            "image/jpeg"
        };
        let b64 = base64::engine::general_purpose::STANDARD.encode(&file_bytes);
        let sys = "Tu es un extracteur de tickets de caisse. Réponds STRICTEMENT en JSON valide: {\"tx_date\":\"YYYY-MM-DD\",\"merchant\":\"Commerçant\",\"label\":\"Achat commerçant\",\"category\":\"Courses|Restauration|Transport|Sport & Loisirs|Logement|Énergie|Télécom|Divers\",\"tx_type\":\"expense\",\"amount\":12.34}";
        let prompt = format!("Extrais la date (défaut {today}), le commerçant, la catégorie et le montant TTC total de ce ticket.");
        let raw = call_llm_with_image(&state.http_client, &sync_cfg.ai_config, sys, &prompt, &b64, mime)
            .await
            .map_err(|e| api_error(StatusCode::BAD_GATEWAY, e))?;
        if let Some(val) = extract_json(&raw) {
            let amt = val["amount"].as_f64().unwrap_or(0.0).abs();
            if amt > 0.0 {
                let lbl = val["label"]
                    .as_str()
                    .or_else(|| val["merchant"].as_str())
                    .unwrap_or("Ticket scanné")
                    .to_string();
                let cat = val["category"].as_str().unwrap_or("Divers").to_string();
                let dt = val["tx_date"]
                    .as_str()
                    .filter(|s| s.len() >= 10)
                    .unwrap_or(&today)
                    .to_string();
                extracted_items.push(ParsedTx {
                    tx_date: dt,
                    label: lbl,
                    category: cat,
                    tx_type: "expense".to_string(),
                    amount: amt,
                    balance_delta: -amt,
                    is_recurring: false,
                    notes: "Ticket scanné par IA".to_string(),
                });
            }
        }
    } else {
        let text = if !file_bytes.is_empty() {
            let is_pdf = low_name.ends_with(".pdf") || file_bytes.starts_with(b"%PDF");
            if is_pdf {
                source_kind = "pdf_statement";
                extract_pdf_layout_text(&file_bytes)
                    .map_err(|e| api_error(StatusCode::BAD_REQUEST, e))?
            } else {
                source_kind = "csv_text";
                String::from_utf8_lossy(&file_bytes).to_string()
            }
        } else {
            raw_text
        };

        let parsed_stmt = parse_statement_text(&text);
        if !parsed_stmt.is_empty() {
            extracted_items = parsed_stmt;
        } else if sync_cfg.ai_config.enabled {
            source_kind = "ai_text_receipt";
            let sys = "Tu es un extracteur de dépenses/tickets. Réponds STRICTEMENT en JSON valide: {\"items\":[{\"tx_date\":\"YYYY-MM-DD\",\"label\":\"Libellé\",\"category\":\"Courses|Restauration|Transport|Abonnements|Logement|Énergie|Télécom|Salaire|Divers\",\"tx_type\":\"expense\",\"amount\":12.34}]}";
            let prompt = format!("Date par défaut: {today}\nTexte à analyser:\n{}", text.chars().take(6000).collect::<String>());
            let raw = call_llm(&state.http_client, &sync_cfg.ai_config, sys, &prompt)
                .await
                .map_err(|e| api_error(StatusCode::BAD_GATEWAY, e))?;
            if let Some(val) = extract_json(&raw) {
                if let Some(arr) = val["items"].as_array() {
                    for it in arr {
                        let amt = it["amount"].as_f64().unwrap_or(0.0).abs();
                        if amt > 0.0 {
                            let tt = it["tx_type"].as_str().unwrap_or("expense").to_string();
                            let delta = if tt == "income" { amt } else { -amt };
                            extracted_items.push(ParsedTx {
                                tx_date: it["tx_date"]
                                    .as_str()
                                    .filter(|s| s.len() >= 10)
                                    .unwrap_or(&today)
                                    .to_string(),
                                label: it["label"].as_str().unwrap_or("Dépense IA").to_string(),
                                category: it["category"].as_str().unwrap_or("Divers").to_string(),
                                tx_type: tt,
                                amount: amt,
                                balance_delta: delta,
                                is_recurring: false,
                                notes: "Extrait par IA".to_string(),
                            });
                        }
                    }
                }
            }
        }
    }

    if extracted_items.is_empty() {
        return Err(api_error(
            StatusCode::BAD_REQUEST,
            "Aucune transaction détectée dans ce document.",
        ));
    }

    let mut imported = 0usize;
    let mut skipped = 0usize;
    let mut target_aid = account_id.unwrap_or(0);

    if auto_save {
        let conn = state
            .db
            .lock()
            .map_err(|_| api_error(StatusCode::INTERNAL_SERVER_ERROR, "DB lock"))?;
        if target_aid <= 0 {
            target_aid = ensure_user_default_account(&conn, auth.user.id).map_err(|e| api_error(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        }
        let now = Utc::now().to_rfc3339();
        for row in &extracted_items {
            let exists: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM transactions WHERE user_id = ?1 AND account_id = ?2 AND tx_date = ?3 AND label = ?4 AND ABS(amount - ?5) < 0.001)",
                    params![auth.user.id, target_aid, row.tx_date, row.label, row.amount],
                    |r| r.get(0),
                )
                .unwrap_or(false);
            if exists {
                skipped += 1;
                continue;
            }
            conn.execute(
                "INSERT INTO transactions (user_id, account_id, tx_date, label, merchant, category, tx_type, amount, is_recurring, notes, created_at)
                 VALUES (?1, ?2, ?3, ?4, '', ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    auth.user.id,
                    target_aid,
                    row.tx_date,
                    row.label,
                    row.category,
                    row.tx_type,
                    row.amount,
                    if row.is_recurring { 1 } else { 0 },
                    format!("Import IA ({source_kind})"),
                    now
                ],
            )
            .map_err(db_err)?;
            imported += 1;
        }
    }

    Ok(Json(json!({
        "ok": true,
        "source": source_kind,
        "detected": extracted_items.len(),
        "imported": imported,
        "skipped": skipped,
        "items": extracted_items
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_natural_expense_and_budget_parser() {
        let res = parse_natural_command("J'ai dépensé 24,50€ chez Carrefour", "2026-12-28");
        assert!(res.is_some());
        let (_msg, acts) = res.unwrap();
        assert_eq!(acts[0]["type"], "add_transaction");
        assert_eq!(acts[0]["amount"], 24.5);

        let b_res = parse_natural_command("Fixe un budget de 400€ pour courses", "2026-12-28");
        assert!(b_res.is_some());
        let (_bmsg, bacts) = b_res.unwrap();
        assert_eq!(bacts[0]["type"], "set_budget");
        assert_eq!(bacts[0]["category"], "Courses");
        assert_eq!(bacts[0]["monthly_limit"], 400.0);
    }
}
