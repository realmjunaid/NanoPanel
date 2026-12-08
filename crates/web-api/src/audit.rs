use serde::Serialize;
use sqlx::SqlitePool;

use crate::db::now;

pub struct Entry<'a> {
    pub actor: &'a str,
    pub action: &'a str,
    pub target: &'a str,
    pub ip: &'a str,
    pub ok: bool,
    pub detail: &'a str,
}

fn clip(s: &str, n: usize) -> String {
    s.chars().take(n).filter(|c| !c.is_control()).collect()
}

pub async fn record(db: &SqlitePool, e: Entry<'_>) {
    // values may come from an attacker (e.g. a login username): clip and strip control chars
    let (actor, target, detail) = (clip(e.actor, 64), clip(e.target, 200), clip(e.detail, 500));
    let e = Entry { actor: &actor, target: &target, detail: &detail, ..e };
    let r = sqlx::query("INSERT INTO audit_log (ts, actor, action, target, ip, ok, detail) VALUES (?, ?, ?, ?, ?, ?, ?)")
        .bind(now())
        .bind(e.actor)
        .bind(e.action)
        .bind(e.target)
        .bind(e.ip)
        .bind(e.ok as i64)
        .bind(e.detail)
        .execute(db)
        .await;
    if let Err(err) = r {
        tracing::error!("failed to write audit log: {err}");
    }
    tracing::info!(actor = e.actor, action = e.action, target = e.target, ip = e.ip, ok = e.ok, "audit");
}

#[derive(Serialize, sqlx::FromRow)]
pub struct Row {
    pub id: i64,
    pub ts: i64,
    pub actor: String,
    pub action: String,
    pub target: String,
    pub ip: String,
    pub ok: bool,
    pub detail: String,
}
