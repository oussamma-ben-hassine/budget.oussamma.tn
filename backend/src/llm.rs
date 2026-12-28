use serde_json::json;

use crate::models::AiConfig;

/// Calls the live LLM synchronized from oussamma.tn Backoffice (Gemini, OpenAI, Mistral, Ollama, LiteLLM).
pub async fn call_llm(
    client: &reqwest::Client,
    cfg: &AiConfig,
    system_prompt: &str,
    user_prompt: &str,
) -> Result<String, String> {
    if !cfg.enabled {
        return Err(
            "IA non activée : connectez le client Sync Super-Admin ou configurez un fournisseur IA dans Console Superadmin."
                .to_string(),
        );
    }
    let timeout = std::time::Duration::from_secs(90);

    match cfg.provider.as_str() {
        "gemini" => {
            if cfg.api_key.trim().is_empty() {
                return Err("Clé API Gemini manquante".to_string());
            }
            let model = if cfg.model.trim().is_empty() {
                "gemini-2.0-flash"
            } else {
                cfg.model.trim()
            };
            let url = format!(
                "https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent?key={}",
                cfg.api_key.trim()
            );
            let body = json!({
                "systemInstruction": { "parts": [{ "text": system_prompt }] },
                "contents": [{ "role": "user", "parts": [{ "text": user_prompt }] }],
                "generationConfig": { "temperature": 0.45 }
            });
            let res = client
                .post(url)
                .json(&body)
                .timeout(timeout)
                .send()
                .await
                .map_err(|e| e.to_string())?;
            if !res.status().is_success() {
                let status = res.status();
                let txt = res.text().await.unwrap_or_default();
                return Err(format!("Gemini HTTP {status}: {txt}"));
            }
            let val: serde_json::Value = res.json().await.map_err(|e| e.to_string())?;
            val["candidates"][0]["content"]["parts"][0]["text"]
                .as_str()
                .map(ToOwned::to_owned)
                .ok_or_else(|| "Réponse Gemini vide".to_string())
        }
        "openai" | "mistral" | "ollama" | "litellm" => {
            if matches!(cfg.provider.as_str(), "openai" | "mistral")
                && cfg.api_key.trim().is_empty()
            {
                return Err(format!("Clé API {} manquante", cfg.provider));
            }
            let default_url = match cfg.provider.as_str() {
                "mistral" => "https://api.mistral.ai/v1/chat/completions",
                "ollama" => "http://localhost:11434/v1/chat/completions",
                "litellm" => "http://litellm:4000/v1/chat/completions",
                _ => "https://api.openai.com/v1/chat/completions",
            };
            let raw_url = cfg.endpoint_url.trim().trim_end_matches('/');
            let url = if raw_url.is_empty() {
                default_url.to_string()
            } else if !raw_url.ends_with("/chat/completions") {
                if raw_url.ends_with("/v1") {
                    format!("{raw_url}/chat/completions")
                } else {
                    format!("{raw_url}/v1/chat/completions")
                }
            } else {
                raw_url.to_string()
            };

            let model = if cfg.model.trim().is_empty() {
                match cfg.provider.as_str() {
                    "mistral" => "mistral-small-latest",
                    "ollama" => "llama3.1",
                    _ => "gpt-4o-mini",
                }
            } else {
                cfg.model.trim()
            };

            let body = json!({
                "model": model,
                "temperature": 0.45,
                "messages": [
                    { "role": "system", "content": system_prompt },
                    { "role": "user", "content": user_prompt }
                ]
            });
            let mut req = client.post(url).json(&body).timeout(timeout);
            if !cfg.api_key.trim().is_empty() {
                req = req.bearer_auth(cfg.api_key.trim());
            }
            let res = req.send().await.map_err(|e| e.to_string())?;
            if !res.status().is_success() {
                let status = res.status();
                let txt = res.text().await.unwrap_or_default();
                return Err(format!("LLM HTTP {status}: {txt}"));
            }
            let val: serde_json::Value = res.json().await.map_err(|e| e.to_string())?;
            val["choices"][0]["message"]["content"]
                .as_str()
                .map(ToOwned::to_owned)
                .ok_or_else(|| "Réponse LLM vide".to_string())
        }
        other => Err(format!("Fournisseur LLM '{other}' non supporté")),
    }
}

/// Extracts the first JSON object from an LLM answer (handles ```json fences).
pub fn extract_json(raw: &str) -> Option<serde_json::Value> {
    let trimmed = raw.trim();
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(trimmed) {
        return Some(v);
    }
    let start = trimmed.find('{')?;
    let end = trimmed.rfind('}')?;
    if end <= start {
        return None;
    }
    serde_json::from_str(&trimmed[start..=end]).ok()
}

/// Calls the live LLM with an image (receipt / ticket de caisse) using base64 multimodal input.
pub async fn call_llm_with_image(
    client: &reqwest::Client,
    cfg: &AiConfig,
    system_prompt: &str,
    user_prompt: &str,
    image_base64: &str,
    mime_type: &str,
) -> Result<String, String> {
    if !cfg.enabled {
        return Err(
            "IA non activée : configurez le Client Sync Super-Admin pour analyser les tickets par IA."
                .to_string(),
        );
    }
    let timeout = std::time::Duration::from_secs(90);

    match cfg.provider.as_str() {
        "gemini" => {
            if cfg.api_key.trim().is_empty() {
                return Err("Clé API Gemini manquante".to_string());
            }
            let model = if cfg.model.trim().is_empty() {
                "gemini-2.0-flash"
            } else {
                cfg.model.trim()
            };
            let url = format!(
                "https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent?key={}",
                cfg.api_key.trim()
            );
            let body = json!({
                "systemInstruction": { "parts": [{ "text": system_prompt }] },
                "contents": [{
                    "role": "user",
                    "parts": [
                        { "text": user_prompt },
                        { "inlineData": { "mimeType": mime_type, "data": image_base64 } }
                    ]
                }],
                "generationConfig": { "temperature": 0.2 }
            });
            let res = client
                .post(url)
                .json(&body)
                .timeout(timeout)
                .send()
                .await
                .map_err(|e| e.to_string())?;
            if !res.status().is_success() {
                let status = res.status();
                let txt = res.text().await.unwrap_or_default();
                return Err(format!("Gemini Vision HTTP {status}: {txt}"));
            }
            let val: serde_json::Value = res.json().await.map_err(|e| e.to_string())?;
            val["candidates"][0]["content"]["parts"][0]["text"]
                .as_str()
                .map(ToOwned::to_owned)
                .ok_or_else(|| "Réponse Gemini Vision vide".to_string())
        }
        "openai" | "mistral" | "ollama" | "litellm" => {
            if matches!(cfg.provider.as_str(), "openai" | "mistral")
                && cfg.api_key.trim().is_empty()
            {
                return Err(format!("Clé API {} manquante", cfg.provider));
            }
            let default_url = match cfg.provider.as_str() {
                "mistral" => "https://api.mistral.ai/v1/chat/completions",
                "ollama" => "http://localhost:11434/v1/chat/completions",
                "litellm" => "http://litellm:4000/v1/chat/completions",
                _ => "https://api.openai.com/v1/chat/completions",
            };
            let raw_url = cfg.endpoint_url.trim().trim_end_matches('/');
            let url = if raw_url.is_empty() {
                default_url.to_string()
            } else if !raw_url.ends_with("/chat/completions") {
                if raw_url.ends_with("/v1") {
                    format!("{raw_url}/chat/completions")
                } else {
                    format!("{raw_url}/v1/chat/completions")
                }
            } else {
                raw_url.to_string()
            };

            let model = if cfg.model.trim().is_empty() {
                match cfg.provider.as_str() {
                    "mistral" => "pixtral-12b-2409",
                    "ollama" => "llava",
                    _ => "gpt-4o-mini",
                }
            } else {
                cfg.model.trim()
            };

            let data_url = format!("data:{mime_type};base64,{image_base64}");
            let body = json!({
                "model": model,
                "temperature": 0.2,
                "messages": [
                    { "role": "system", "content": system_prompt },
                    {
                        "role": "user",
                        "content": [
                            { "type": "text", "text": user_prompt },
                            { "type": "image_url", "image_url": { "url": data_url } }
                        ]
                    }
                ]
            });
            let mut req = client.post(url).json(&body).timeout(timeout);
            if !cfg.api_key.trim().is_empty() {
                req = req.bearer_auth(cfg.api_key.trim());
            }
            let res = req.send().await.map_err(|e| e.to_string())?;
            if !res.status().is_success() {
                let status = res.status();
                let txt = res.text().await.unwrap_or_default();
                return Err(format!("LLM Vision HTTP {status}: {txt}"));
            }
            let val: serde_json::Value = res.json().await.map_err(|e| e.to_string())?;
            val["choices"][0]["message"]["content"]
                .as_str()
                .map(ToOwned::to_owned)
                .ok_or_else(|| "Réponse LLM Vision vide".to_string())
        }
        other => Err(format!("Fournisseur LLM '{other}' non supporté")),
    }
}
