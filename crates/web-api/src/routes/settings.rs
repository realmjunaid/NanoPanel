use axum::extract::State;
use axum::Json;
use serde::{Deserialize, Serialize};

use crate::audit::{self, Entry};
use crate::auth::AuthUser;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::telegram;

#[derive(Serialize)]
pub struct TelegramView {
    pub configured: bool,
    pub chat_id: Option<String>,
    pub token_set: bool,
}

pub async fn get_telegram(State(st): State<AppState>, _u: AuthUser) -> ApiResult<Json<TelegramView>> {
    let token: Option<(Option<Vec<u8>>,)> = sqlx::query_as("SELECT value_enc FROM settings WHERE key='telegram_token'")
        .fetch_optional(&st.db)
        .await?;
    let chat: Option<(Option<String>,)> = sqlx::query_as("SELECT value FROM settings WHERE key='telegram_chat_id'")
        .fetch_optional(&st.db)
        .await?;
    let token_set = token.and_then(|t| t.0).is_some();
    let chat_id = chat.and_then(|c| c.0);
    Ok(Json(TelegramView { configured: token_set && chat_id.is_some(), chat_id, token_set }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TelegramReq {
    /// Omit to keep the stored token.
    pub bot_token: Option<String>,
    pub chat_id: String,
}

pub async fn put_telegram(State(st): State<AppState>, user: AuthUser, Json(req): Json<TelegramReq>) -> ApiResult<Json<TelegramView>> {
    let chat = req.chat_id.trim().to_string();
    nanopanel_core::validate::telegram_chat_id(&chat)?;
    if let Some(tok) = req.bot_token.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        nanopanel_core::validate::telegram_bot_token(tok)?;
        sqlx::query("INSERT INTO settings (key, value_enc) VALUES ('telegram_token', ?) ON CONFLICT(key) DO UPDATE SET value_enc = excluded.value_enc")
            .bind(st.secrets.seal(tok.as_bytes()))
            .execute(&st.db)
            .await?;
    }
    sqlx::query("INSERT INTO settings (key, value) VALUES ('telegram_chat_id', ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value")
        .bind(&chat)
        .execute(&st.db)
        .await?;
    audit::record(&st.db, Entry { actor: &user.username, action: "settings.telegram_updated", target: "", ip: &user.ip, ok: true, detail: "" }).await;
    get_telegram(State(st), user).await
}

pub async fn delete_telegram(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<TelegramView>> {
    sqlx::query("DELETE FROM settings WHERE key IN ('telegram_token','telegram_chat_id')").execute(&st.db).await?;
    audit::record(&st.db, Entry { actor: &user.username, action: "settings.telegram_removed", target: "", ip: &user.ip, ok: true, detail: "" }).await;
    get_telegram(State(st), user).await
}

pub async fn test_telegram(State(st): State<AppState>, user: AuthUser) -> ApiResult<Json<serde_json::Value>> {
    let cfg = telegram::load(&st).await.ok_or_else(|| {
        ApiError::bad_request("Telegram is not set up yet.").hint("Save a bot token and chat id first.")
    })?;
    let r = telegram::send(&st, &cfg, "Test message. Alerts are working.").await;
    audit::record(&st.db, Entry { actor: &user.username, action: "settings.telegram_test", target: "", ip: &user.ip, ok: r.is_ok(), detail: r.as_ref().err().map(String::as_str).unwrap_or("") }).await;
    r.map_err(|e| ApiError::bad_request(e))?;
    Ok(Json(serde_json::json!({ "ok": true })))
}
