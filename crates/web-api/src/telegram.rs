//! Telegram alerts. The bot token is stored encrypted in `settings`.

use crate::state::AppState;

pub struct TelegramConfig {
    pub token: String,
    pub chat_id: String,
}

pub async fn load(st: &AppState) -> Option<TelegramConfig> {
    let row: Option<(Option<Vec<u8>>,)> = sqlx::query_as("SELECT value_enc FROM settings WHERE key = 'telegram_token'")
        .fetch_optional(&st.db)
        .await
        .ok()?;
    let token = st.secrets.open(&row?.0?).ok()?;
    let chat: Option<(Option<String>,)> = sqlx::query_as("SELECT value FROM settings WHERE key = 'telegram_chat_id'")
        .fetch_optional(&st.db)
        .await
        .ok()?;
    Some(TelegramConfig { token: String::from_utf8(token).ok()?, chat_id: chat?.0? })
}

/// Send a message now. Returns a human-readable error on failure.
pub async fn send(st: &AppState, cfg: &TelegramConfig, text: &str) -> Result<(), String> {
    let url = format!("{}/bot{}/sendMessage", st.telegram_api, cfg.token);
    let body = serde_json::json!({
        "chat_id": cfg.chat_id,
        "text": format!("[{}] {}", nanopanel_core::PRODUCT_NAME, text),
        "disable_web_page_preview": true,
    });
    match st.http.post(&url).json(&body).send().await {
        Ok(r) if r.status().is_success() => Ok(()),
        Ok(r) => Err(match r.status().as_u16() {
            401 | 404 => "Telegram rejected the bot token.".into(),
            400 | 403 => "Telegram rejected the chat id. Send /start to your bot first.".into(),
            s => format!("Telegram answered with HTTP {s}."),
        }),
        // never include the URL (it contains the token) in the error
        Err(_) => Err("Could not reach Telegram. Check the server's internet connection.".into()),
    }
}

/// Fire-and-forget alert; does nothing if Telegram is not configured.
pub fn alert(st: &AppState, text: String) {
    let st = st.clone();
    tokio::spawn(async move {
        if let Some(cfg) = load(&st).await {
            if let Err(e) = send(&st, &cfg, &text).await {
                tracing::warn!("telegram alert failed: {e}");
            }
        }
    });
}
