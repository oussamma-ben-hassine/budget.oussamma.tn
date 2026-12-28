use std::io::Write;
use std::process::Command;

use crate::budget::auto_categorize;

#[derive(Debug, Clone, serde::Serialize)]
pub struct ParsedTx {
    pub tx_date: String,
    pub label: String,
    pub category: String,
    pub tx_type: String,
    pub amount: f64,
    pub balance_delta: f64,
    pub is_recurring: bool,
    pub notes: String,
}

fn parse_fr_amount(s: &str) -> Option<f64> {
    let clean = s
        .trim()
        .replace('€', "")
        .replace('.', "") // thousands separator in SG e.g. 2.974,96
        .replace(' ', "")
        .replace('\u{a0}', "")
        .replace(',', ".");
    if clean.is_empty() {
        return None;
    }
    clean.parse::<f64>().ok()
}

fn parse_csv_amount(s: &str) -> Option<f64> {
    let mut clean = s
        .trim()
        .trim_matches('"')
        .replace('€', "")
        .replace(' ', "")
        .replace('\u{a0}', "");
    // If both '.' and ',' exist, assume '.' is thousands if ',' is last
    if clean.contains(',') && clean.contains('.') {
        if clean.rfind(',') > clean.rfind('.') {
            clean = clean.replace('.', "").replace(',', ".");
        } else {
            clean = clean.replace(',', "");
        }
    } else {
        clean = clean.replace(',', ".");
    }
    clean.parse::<f64>().ok()
}

pub fn normalize_date(tok: &str) -> Option<String> {
    let t = tok.trim().trim_matches('"');
    if t.len() >= 10 && &t[4..5] == "-" && &t[7..8] == "-" {
        return Some(t[..10].to_string());
    }
    if t.len() >= 10 && &t[2..3] == "/" && &t[5..6] == "/" {
        let d = &t[0..2];
        let m = &t[3..5];
        let y = &t[6..10];
        if d.chars().all(|c| c.is_ascii_digit())
            && m.chars().all(|c| c.is_ascii_digit())
            && y.chars().all(|c| c.is_ascii_digit())
        {
            return Some(format!("{y}-{m}-{d}"));
        }
    }
    None
}

fn month_fr_to_num(m: &str) -> Option<&'static str> {
    match m.trim_end_matches('.').to_lowercase().as_str() {
        "janv" | "janvier" => Some("01"),
        "févr" | "fevr" | "février" | "fevrier" => Some("02"),
        "mars" => Some("03"),
        "avr" | "avril" => Some("04"),
        "mai" => Some("05"),
        "juin" => Some("06"),
        "juil" | "juillet" => Some("07"),
        "août" | "aout" => Some("08"),
        "sept" | "septembre" => Some("09"),
        "oct" | "octobre" => Some("10"),
        "nov" | "novembre" => Some("11"),
        "déc" | "dec" | "décembre" | "decembre" => Some("12"),
        _ => None,
    }
}

pub fn extract_pdf_layout_text(bytes: &[u8]) -> Result<String, String> {
    let tmp_path = format!("/tmp/sb_import_{}.pdf", std::process::id());
    {
        let mut f = std::fs::File::create(&tmp_path).map_err(|e| e.to_string())?;
        f.write_all(bytes).map_err(|e| e.to_string())?;
    }
    let out = Command::new("pdftotext")
        .arg("-layout")
        .arg(&tmp_path)
        .arg("-")
        .output();
    let _ = std::fs::remove_file(&tmp_path);

    let out = out.map_err(|e| format!("pdftotext indisponible : {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "Erreur lecture PDF : {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

pub fn parse_statement_text(text: &str) -> Vec<ParsedTx> {
    if text.contains("SOCIETE GENERALE") || text.contains("RELEVÉ DES OPÉRATIONS") {
        let txs = parse_sg_layout(text);
        if !txs.is_empty() {
            return txs;
        }
    }
    if text.contains("Revolut") && text.contains("Transactions du compte") {
        let txs = parse_revolut_layout(text);
        if !txs.is_empty() {
            return txs;
        }
    }
    parse_csv_text(text)
}

fn find_char_col(line: &str, needle: &str) -> Option<usize> {
    line.find(needle).map(|byte_idx| line[..byte_idx].chars().count())
}

pub fn parse_sg_layout(text: &str) -> Vec<ParsedTx> {
    let mut txs: Vec<ParsedTx> = Vec::new();
    let mut debit_col: Option<usize> = None;
    let mut credit_col: Option<usize> = None;

    struct RawSg {
        date: String,
        desc_parts: Vec<String>,
        debit: f64,
        credit: f64,
    }
    let mut current: Option<RawSg> = None;

    let flush = |cur: Option<RawSg>, out: &mut Vec<ParsedTx>| {
        if let Some(c) = cur {
            let full_label = c
                .desc_parts
                .into_iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");
            let (amt, hint) = if c.credit > 0.0 {
                (c.credit, "income")
            } else {
                (c.debit, "expense")
            };
            if amt > 0.0 && !full_label.is_empty() {
                let (cat, ttype, is_rec) = auto_categorize(&full_label, Some(hint));
                let rounded = (amt * 100.0).round() / 100.0;
                let delta = if hint == "income" { rounded } else { -rounded };
                out.push(ParsedTx {
                    tx_date: c.date,
                    label: full_label.chars().take(180).collect(),
                    category: cat.to_string(),
                    tx_type: ttype.to_string(),
                    amount: rounded,
                    balance_delta: delta,
                    is_recurring: is_rec,
                    notes: "Import PDF SG".to_string(),
                });
            }
        }
    };

    for line in text.lines() {
        if line.contains("Nature de l'opération") && line.contains("Débit") && line.contains("Crédit") {
            debit_col = find_char_col(line, "Débit");
            credit_col = find_char_col(line, "Crédit");
            continue;
        }
        if line.contains("TOTAUX DES MOUVEMENTS")
            || line.contains("NOUVEAU SOLDE")
            || line.contains("SOLDE AU ")
            || line.contains("SOLDE PRÉCÉDENT")
        {
            flush(current.take(), &mut txs);
            continue;
        }
        // Ignore footer/header boilerplate
        if line.contains("Société Générale")
            || line.contains("Pour toute réclamation")
            || line.contains("suite >>>")
            || line.contains("N° ADEME")
            || line.contains("IMPRIM'VERT")
            || line.contains("haussmann")
            || line.trim().is_empty()
        {
            continue;
        }

        let trimmed = line.trim_start();
        // Check if starts with DD/MM/YYYY DD/MM/YYYY
        let chars: Vec<char> = trimmed.chars().collect();
        let starts_with_dates = chars.len() >= 21
            && chars[2] == '/'
            && chars[5] == '/'
            && chars[10] == ' '
            && chars[13] == '/'
            && chars[16] == '/';

        if starts_with_dates {
            flush(current.take(), &mut txs);
            let date_tok: String = chars[0..10].iter().collect();
            if let Some(iso_date) = normalize_date(&date_tok) {
                // Find trailing amount token at end of line
                let line_trimmed_end = line.trim_end();
                let mut debit_val = 0.0;
                let mut credit_val = 0.0;
                let mut desc_end_byte = line_trimmed_end.len();

                if let Some(last_space) = line_trimmed_end.rfind(' ') {
                    let candidate = &line_trimmed_end[last_space + 1..];
                    if candidate.contains(',') && candidate.chars().all(|c| c.is_ascii_digit() || c == ',' || c == '.') {
                        if let Some(val) = parse_fr_amount(candidate) {
                            let amt_col = line_trimmed_end[..last_space + 1].chars().count();
                            let is_credit = match (debit_col, credit_col) {
                                (Some(dc), Some(cc)) => (amt_col as isize - cc as isize).abs() < (amt_col as isize - dc as isize).abs(),
                                _ => amt_col > 145,
                            };
                            if is_credit {
                                credit_val = val;
                            } else {
                                debit_val = val;
                            }
                            desc_end_byte = last_space;
                        }
                    }
                }

                // Extract description after second date
                let after_dates = line
                    .get(line.find(&date_tok).unwrap_or(0) + 21..desc_end_byte.min(line.len()))
                    .unwrap_or("")
                    .trim()
                    .to_string();

                current = Some(RawSg {
                    date: iso_date,
                    desc_parts: vec![after_dates],
                    debit: debit_val,
                    credit: credit_val,
                });
            }
        } else if let Some(ref mut cur) = current {
            let t = line.trim();
            // Sometimes amount is on a continuation line in SG!
            if cur.debit == 0.0 && cur.credit == 0.0 {
                if let Some(val) = parse_fr_amount(t) {
                    let amt_col = line.chars().count() - t.chars().count();
                    let is_credit = match (debit_col, credit_col) {
                        (Some(dc), Some(cc)) => (amt_col as isize - cc as isize).abs() < (amt_col as isize - dc as isize).abs(),
                        _ => amt_col > 145,
                    };
                    if is_credit {
                        cur.credit = val;
                    } else {
                        cur.debit = val;
                    }
                    continue;
                }
            }
            if !t.is_empty() && !t.starts_with("1 Depuis") && !t.starts_with("1. L'agence") && !t.starts_with("2. Le Service") {
                cur.desc_parts.push(t.to_string());
            }
        }
    }
    flush(current.take(), &mut txs);
    txs
}

pub fn parse_revolut_layout(text: &str) -> Vec<ParsedTx> {
    let mut txs: Vec<ParsedTx> = Vec::new();
    let mut in_eur = false;
    let mut in_compte_tx = false;
    let mut in_pockets = false;
    let mut sortant_col: Option<usize> = None;
    let mut entrant_col: Option<usize> = None;

    struct RawRev {
        date: String,
        desc_parts: Vec<String>,
        sortant: f64,
        entrant: f64,
    }
    let mut current: Option<RawRev> = None;

    let flush = |cur: Option<RawRev>, out: &mut Vec<ParsedTx>| {
        if let Some(c) = cur {
            let full_label = c
                .desc_parts
                .into_iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");
            let (amt, hint) = if c.entrant > 0.0 {
                (c.entrant, "income")
            } else {
                (c.sortant, "expense")
            };
            if amt > 0.0 && !full_label.is_empty() {
                let (cat, ttype, is_rec) = auto_categorize(&full_label, Some(hint));
                let rounded = (amt * 100.0).round() / 100.0;
                let delta = if hint == "income" { rounded } else { -rounded };
                out.push(ParsedTx {
                    tx_date: c.date,
                    label: full_label.chars().take(180).collect(),
                    category: cat.to_string(),
                    tx_type: ttype.to_string(),
                    amount: rounded,
                    balance_delta: delta,
                    is_recurring: is_rec,
                    notes: "Import PDF Revolut".to_string(),
                });
            }
        }
    };

    for line in text.lines() {
        let t = line.trim();
        if t.starts_with("Relevé ") {
            flush(current.take(), &mut txs);
            let now_eur = t.starts_with("Relevé EUR");
            if !now_eur {
                in_compte_tx = false;
                in_pockets = false;
            }
            in_eur = now_eur;
            continue;
        }
        if !in_eur {
            continue;
        }
        if t.starts_with("Transactions des Pockets") {
            flush(current.take(), &mut txs);
            in_compte_tx = false;
            in_pockets = true;
            continue;
        }
        if t.starts_with("Transactions du compte") {
            in_compte_tx = true;
            in_pockets = false;
            continue;
        }
        if t.contains("Date") && t.contains("Argent sortant") && t.contains("Argent entrant") {
            sortant_col = find_char_col(line, "Argent sortant");
            entrant_col = find_char_col(line, "Argent entrant");
            if !in_pockets {
                in_compte_tx = true;
            }
            continue;
        }
        if !in_compte_tx {
            continue;
        }
        if t.starts_with("Signaler une carte") || t.starts_with("© 2026 Revolut") || t.is_empty() {
            continue;
        }

        // Check if starts with D(D) mois_fr YYYY
        let parts: Vec<&str> = t.split_whitespace().collect();
        if parts.len() >= 4
            && parts[0].chars().all(|c| c.is_ascii_digit())
            && parts[0].len() <= 2
            && parts[2].len() == 4
            && parts[2].chars().all(|c| c.is_ascii_digit())
        {
            if let Some(m_num) = month_fr_to_num(parts[1]) {
                flush(current.take(), &mut txs);
                let day: u32 = parts[0].parse().unwrap_or(1);
                let iso_date = format!("{}-{}-{:02}", parts[2], m_num, day);

                // Find € amounts with their char column
                let mut sortant = 0.0;
                let mut entrant = 0.0;
                let mut desc_end_col = line.chars().count();

                let mut idx = 0usize;
                for (b_idx, ch) in line.char_indices() {
                    if ch == '€' {
                        // scan backwards for number start
                        let before = &line[..b_idx];
                        if let Some(sp) = before.rfind("  ") {
                            let num_str = before[sp..].trim();
                            if let Some(val) = parse_fr_amount(num_str) {
                                let num_col = before[..sp].chars().count();
                                let sc = sortant_col.unwrap_or(140);
                                let ec = entrant_col.unwrap_or(190);
                                if (num_col as isize - sc as isize).abs() < 25 {
                                    sortant = val;
                                    desc_end_col = desc_end_col.min(num_col);
                                } else if (num_col as isize - ec as isize).abs() < 25 {
                                    entrant = val;
                                    desc_end_col = desc_end_col.min(num_col);
                                }
                            }
                        }
                    }
                    idx = b_idx;
                }
                let _ = idx;

                // Extract description between year and first amount column
                let year_pos = line.find(parts[2]).unwrap_or(0) + 4;
                let desc_slice: String = line
                    .chars()
                    .take(desc_end_col)
                    .collect();
                let desc = desc_slice
                    .get(year_pos.min(desc_slice.len())..)
                    .unwrap_or("")
                    .trim()
                    .to_string();

                current = Some(RawRev {
                    date: iso_date,
                    desc_parts: vec![desc],
                    sortant,
                    entrant,
                });
                continue;
            }
        }

        if let Some(ref mut cur) = current {
            if !t.starts_with("Revolut Bank") && !t.starts_with("Obtenir de l'aide") && !t.starts_with("Scanner le QR") && !t.starts_with("Date Description") {
                cur.desc_parts.push(t.to_string());
            }
        }
    }
    flush(current.take(), &mut txs);
    txs
}

pub fn parse_csv_text(text: &str) -> Vec<ParsedTx> {
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.to_lowercase().starts_with("date") || trimmed.to_lowercase().starts_with("type,") {
            continue;
        }
        let sep = if trimmed.contains(';') {
            ';'
        } else if trimmed.contains('\t') {
            '\t'
        } else {
            ','
        };
        let parts: Vec<&str> = trimmed.split(sep).map(|s| s.trim().trim_matches('"')).collect();
        if parts.len() >= 3 {
            // Standard: Date ; Libelle ; Montant  OR Date ; Libelle ; Debit ; Credit
            if let Some(iso_date) = normalize_date(parts[0]) {
                let label = parts[1].to_string();
                if parts.len() >= 4 {
                    let deb = parse_csv_amount(parts[2]).unwrap_or(0.0).abs();
                    let cred = parse_csv_amount(parts[3]).unwrap_or(0.0).abs();
                    if deb > 0.0 {
                        let (cat, ttype, rec) = auto_categorize(&label, Some("expense"));
                        out.push(ParsedTx { tx_date: iso_date, label, category: cat.into(), tx_type: ttype.into(), amount: deb, balance_delta: -deb, is_recurring: rec, notes: "Import CSV".into() });
                        continue;
                    } else if cred > 0.0 {
                        let (cat, ttype, rec) = auto_categorize(&label, Some("income"));
                        out.push(ParsedTx { tx_date: iso_date, label, category: cat.into(), tx_type: ttype.into(), amount: cred, balance_delta: cred, is_recurring: rec, notes: "Import CSV".into() });
                        continue;
                    }
                }
                if let Some(amt) = parse_csv_amount(parts[2]) {
                    let hint = if amt < 0.0 { "expense" } else { "income" };
                    let (cat, ttype, rec) = auto_categorize(&label, Some(hint));
                    let delta = if amt < 0.0 { -amt.abs() } else { amt.abs() };
                    out.push(ParsedTx { tx_date: iso_date, label, category: cat.into(), tx_type: ttype.into(), amount: amt.abs(), balance_delta: delta, is_recurring: rec, notes: "Import CSV".into() });
                }
            }
            // Revolut CSV format: Type,Produit,Date de début,Date de fin,Description,Montant,Frais,...
            else if parts.len() >= 6 {
                if let Some(iso_date) = normalize_date(parts[2]) {
                    let label = parts[4].to_string();
                    if let Some(amt) = parse_csv_amount(parts[5]) {
                        let hint = if amt < 0.0 { "expense" } else { "income" };
                        let (cat, ttype, rec) = auto_categorize(&label, Some(hint));
                        let delta = if amt < 0.0 { -amt.abs() } else { amt.abs() };
                        out.push(ParsedTx { tx_date: iso_date, label, category: cat.into(), tx_type: ttype.into(), amount: amt.abs(), balance_delta: delta, is_recurring: rec, notes: "Import CSV Revolut".into() });
                    }
                }
            }
        }
    }
    out
}

pub fn extract_sg_closing_balance(text: &str) -> Option<(String, f64)> {
    for line in text.lines() {
        if let Some(pos) = line.find("NOUVEAU SOLDE AU ") {
            let rest = line[pos + "NOUVEAU SOLDE AU ".len()..].trim();
            if rest.len() >= 10 {
                let date_tok = &rest[..10];
                if let Some(iso_date) = normalize_date(date_tok) {
                    let after_date = rest[10..].trim();
                    let is_neg = after_date.starts_with('-');
                    let num_part = after_date.trim_start_matches(['+', '-', ' ']);
                    if let Some(val) = parse_fr_amount(num_part) {
                        let signed = if is_neg { -val.abs() } else { val.abs() };
                        return Some((iso_date, (signed * 100.0).round() / 100.0));
                    }
                }
            }
        }
    }
    None
}
