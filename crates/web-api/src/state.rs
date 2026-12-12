use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use sqlx::SqlitePool;

use crate::config::{Cidr, Config};
use crate::crypto::SecretBox;
use crate::ratelimit::RateLimiter;
use crate::stats::StatsSampler;

/// A login that passed the password step and waits for its 2FA code.
pub struct PendingLogin {
    pub user_id: i64,
    pub username: String,
    pub expires_at: i64,
    pub attempts: u32,
}

#[derive(Clone)]
pub struct AppState {
    pub inner: Arc<Inner>,
}

pub struct Inner {
    pub cfg: Config,
    pub db: SqlitePool,
    pub secrets: SecretBox,
    pub limiter: RateLimiter,
    /// MCP calls per AI key per minute.
    pub mcp_calls: RateLimiter,
    /// Bad AI keys per IP.
    pub mcp_bad_auth: RateLimiter,
    pub pending: Mutex<HashMap<String, PendingLogin>>,
    pub stats: StatsSampler,
    pub allowlist: Vec<Cidr>,
    pub http: reqwest::Client,
    /// Base URL of the Telegram Bot API (overridable in tests).
    pub telegram_api: String,
    /// Base URL of the GitHub REST API (overridable in tests).
    pub github_api: String,
    /// Last alert time per key, so the same alert is not sent over and over.
    pub alerts_sent: Mutex<HashMap<String, i64>>,
    pub monitor: crate::monitoring::Monitor,
    /// Backups and restore tests run one at a time.
    pub backup_lock: tokio::sync::Mutex<()>,
}

impl std::ops::Deref for AppState {
    type Target = Inner;
    fn deref(&self) -> &Inner { &self.inner }
}

impl AppState {
    pub async fn new(cfg: Config) -> anyhow::Result<AppState> {
        std::fs::create_dir_all(&cfg.data_dir)?;
        let db = crate::db::connect(&cfg.db_path()).await?;
        let secrets = SecretBox::load_or_create(&cfg.master_key_path())?;
        let allowlist = cfg.allowlist()?;
        let cfg_github = cfg.github_api.clone().unwrap_or_else(|| "https://api.github.com".into());
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(10))
            .build()?;
        Ok(AppState {
            inner: Arc::new(Inner {
                cfg,
                db,
                secrets,
                limiter: RateLimiter::new(10, 15 * 60),
                mcp_calls: RateLimiter::new(crate::ai_keys::CALLS_PER_MINUTE, 60),
                mcp_bad_auth: RateLimiter::new(20, 15 * 60),
                pending: Mutex::new(HashMap::new()),
                stats: StatsSampler::new(),
                allowlist,
                http,
                telegram_api: "https://api.telegram.org".into(),
                github_api: cfg_github,
                alerts_sent: Mutex::new(HashMap::new()),
                monitor: Default::default(),
                backup_lock: tokio::sync::Mutex::new(()),
            }),
        })
    }

    /// Test-only: replace the GitHub API base URL.
    pub fn with_github_api(self, url: String) -> AppState {
        let inner = Arc::try_unwrap(self.inner).ok().expect("no other references");
        AppState { inner: Arc::new(Inner { github_api: url, ..inner }) }
    }

    /// Test-only: replace the Telegram API base URL.
    pub fn with_telegram_api(self, url: String) -> AppState {
        let inner = Arc::try_unwrap(self.inner).ok().expect("no other references");
        AppState { inner: Arc::new(Inner { telegram_api: url, ..inner }) }
    }
}
