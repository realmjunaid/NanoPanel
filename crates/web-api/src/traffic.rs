//! Bandwidth: bytes per day for the server and every project, the billing
//! month, the server's monthly quota (entered by the owner: providers do
//! not tell the server), per-project monthly limits with alerts at 80% and
//! 100%, and pausing a project that used up its limit.
//!
//! A project's usage is what it sent: Nginx responses to visitors plus
//! outbound traffic of its Linux user. The server's usage is everything its
//! network cards sent and received (loopback left out).

use std::collections::HashMap;

use axum::extract::{Path, State};
use axum::Json;
use nanopanel_core::protocol::{AgentCommand, AgentResponse};
use nanopanel_core::site;
use serde::{Deserialize, Serialize};

use crate::agent_client::call;
use crate::audit::{self, Entry};
use crate::auth::AuthUser;
use crate::db::now;
use crate::error::{ApiError, ApiResult};
use crate::monitoring::alert_once;
use crate::state::AppState;

pub const GB: u64 = 1_000_000_000;
const DAY: i64 = 86_400;

// ---- dates (UTC, proleptic Gregorian; H. Hinnant's civil algorithms) ----

pub fn ymd(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

pub fn days(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn add_month(y: i64, m: u32) -> (i64, u32) {
    if m == 12 { (y + 1, 1) } else { (y, m + 1) }
}

/// The billing month that contains `t`: it starts on `reset_day` (1-28).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Period {
    /// First day (days since 1970-01-01, UTC).
    pub start_day: i64,
    /// First day of the next period.
    pub end_day: i64,
    /// "YYYY-MM-DD" of the first day.
    pub key: String,
}

pub fn period(t: i64, reset_day: u32) -> Period {
    let rd = reset_day.clamp(1, 28);
    let (y, m, d) = ymd(t.div_euclid(DAY));
    let (sy, sm) = if d >= rd { (y, m) } else if m == 1 { (y - 1, 12) } else { (y, m - 1) };
    let (ey, em) = add_month(sy, sm);
    Period { start_day: days(sy, sm, rd), end_day: days(ey, em, rd), key: format!("{sy:04}-{sm:02}-{rd:02}") }
}

// ---- settings ----

async fn setting(st: &AppState, key: &str) -> Option<String> {
    sqlx::query_as::<_, (Option<String>,)>("SELECT value FROM settings WHERE key = ?").bind(key).fetch_optional(&st.db).await.ok().flatten().and_then(|r| r.0)
}

async fn put_setting(st: &AppState, key: &str, value: &str) -> ApiResult<()> {
    sqlx::query("INSERT INTO settings (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value").bind(key).bind(value).execute(&st.db).await?;
    Ok(())
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct ServerPlan {
    /// The provider's monthly bandwidth quota in GB; 0 = not entered.
    pub quota_gb: u64,
    /// Day of the month the provider resets the count (1-28).
    pub reset_day: u32,
}

pub async fn server_plan(st: &AppState) -> ServerPlan {
    let quota_gb = setting(st, "bandwidth_quota_gb").await.and_then(|v| v.parse().ok()).unwrap_or(0);
    let reset_day = setting(st, "bandwidth_reset_day").await.and_then(|v| v.parse().ok()).filter(|d| (1..=28).contains(d)).unwrap_or(1);
    ServerPlan { quota_gb, reset_day }
}

/// Port speed of the main network card in Mbit/s, if the card reports one
/// (virtual cards of most VPS do not).
pub fn port_speed_mbps() -> Option<u32> {
    let rd = std::fs::read_dir("/sys/class/net").ok()?;
    rd.flatten()
        .filter(|e| e.file_name() != "lo" && e.path().join("device").exists())
        .filter_map(|e| std::fs::read_to_string(e.path().join("speed")).ok()?.trim().parse::<i64>().ok())
        .filter(|s| *s > 0 && *s < 10_000_000)
        .max()
        .map(|s| s as u32)
}

// ---- recording ----

/// Add bytes to today's row of each project (0 = the server).
pub async fn record(st: &AppState, t: i64, rows: &[(i64, u64, u64)]) {
    let day = t.div_euclid(DAY);
    for &(id, rx, tx) in rows.iter().filter(|r| r.1 > 0 || r.2 > 0) {
        let _ = sqlx::query("INSERT INTO traffic_daily (day, project_id, rx, tx) VALUES (?,?,?,?) ON CONFLICT(day, project_id) DO UPDATE SET rx = rx + excluded.rx, tx = tx + excluded.tx")
            .bind(day)
            .bind(id)
            .bind(rx.min(i64::MAX as u64) as i64)
            .bind(tx.min(i64::MAX as u64) as i64)
            .execute(&st.db)
            .await;
    }
}

/// rx and tx of every project (and the server, 0) in the period.
pub async fn totals(st: &AppState, p: &Period) -> HashMap<i64, (u64, u64)> {
    sqlx::query_as::<_, (i64, i64, i64)>("SELECT project_id, SUM(rx), SUM(tx) FROM traffic_daily WHERE day >= ? AND day < ? GROUP BY project_id")
        .bind(p.start_day)
        .bind(p.end_day)
        .fetch_all(&st.db)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|(id, rx, tx)| (id, (rx.max(0) as u64, tx.max(0) as u64)))
        .collect()
}

#[derive(Debug, Serialize)]
pub struct DayRow {
    /// Unix time of the day's start (UTC).
    pub ts: i64,
    pub rx: u64,
    pub tx: u64,
}

async fn daily(st: &AppState, id: i64, p: &Period) -> Vec<DayRow> {
    let rows: Vec<(i64, i64, i64)> = sqlx::query_as("SELECT day, rx, tx FROM traffic_daily WHERE project_id = ? AND day >= ? AND day < ? ORDER BY day")
        .bind(id)
        .bind(p.start_day)
        .bind(p.end_day)
        .fetch_all(&st.db)
        .await
        .unwrap_or_default();
    let got: HashMap<i64, (i64, i64)> = rows.into_iter().map(|(d, rx, tx)| (d, (rx, tx))).collect();
    let today = now().div_euclid(DAY);
    (p.start_day..p.end_day.min(today + 1))
        .map(|d| {
            let (rx, tx) = got.get(&d).copied().unwrap_or((0, 0));
            DayRow { ts: d * DAY, rx: rx.max(0) as u64, tx: tx.max(0) as u64 }
        })
        .collect()
}

/// Days older than a year go.
pub async fn prune(st: &AppState) {
    let _ = sqlx::query("DELETE FROM traffic_daily WHERE day < ?").bind(now().div_euclid(DAY) - 400).execute(&st.db).await;
}

// ---- limits ----

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Limit {
    /// GB per billing month; 0 = no limit.
    pub monthly_gb: u64,
    /// Pause the project when the limit is reached.
    pub stop: bool,
}

/// project id -> name, for sites (id) and container projects (-id).
async fn names(st: &AppState) -> HashMap<i64, String> {
    let mut m: HashMap<i64, String> = sqlx::query_as::<_, (i64, String)>("SELECT id, name FROM sites").fetch_all(&st.db).await.unwrap_or_default().into_iter().collect();
    let c: Vec<(i64, String)> = sqlx::query_as("SELECT id, name FROM containers").fetch_all(&st.db).await.unwrap_or_default();
    m.extend(c.into_iter().map(|(id, n)| (-id, n)));
    m
}

fn fmt_gb(b: u64) -> String {
    let g = b as f64 / GB as f64;
    if g >= 100.0 { format!("{g:.0} GB") } else { format!("{g:.1} GB") }
}

/// After each sample: alerts at 80% and 100%, pausing projects that used
/// up their limit (when asked to), and bringing paused projects back in a
/// new billing month or after their limit was raised or removed.
pub async fn enforce(st: &AppState) {
    let plan = server_plan(st).await;
    let p = period(now(), plan.reset_day);
    let used = totals(st, &p).await;

    if plan.quota_gb > 0 {
        let (rx, tx) = used.get(&0).copied().unwrap_or((0, 0));
        let total = rx + tx;
        let pct = total * 100 / (plan.quota_gb * GB);
        for level in [100u64, 80] {
            if pct >= level {
                let key = format!("bw:server:{}:{level}", p.key);
                alert_once(st, &key, 40 * DAY, "server", format!("The server used {pct}% of its monthly bandwidth: {} of {} GB.", fmt_gb(total), plan.quota_gb)).await;
                break;
            }
        }
    }

    let limits: Vec<(i64, i64, i64, Option<String>)> = sqlx::query_as("SELECT project_id, monthly_gb, stop, paused_month FROM traffic_limits").fetch_all(&st.db).await.unwrap_or_default();
    if limits.is_empty() {
        return;
    }
    let names = names(st).await;
    for (id, gb, stop, paused_month) in limits {
        let Some(name) = names.get(&id) else {
            let _ = sqlx::query("DELETE FROM traffic_limits WHERE project_id = ?").bind(id).execute(&st.db).await;
            continue;
        };
        let (rx, tx) = used.get(&id).copied().unwrap_or((0, 0));
        let total = rx + tx;
        let over = gb > 0 && total >= gb as u64 * GB;
        if let Some(pm) = paused_month {
            // bring it back: a new month, or no longer over (limit raised,
            // removed, or pausing turned off)
            if pm != p.key || !over || stop == 0 {
                match call(&st.cfg.agent_socket, &AgentCommand::TrafficPause { name: name.clone(), paused: false }).await {
                    Ok(AgentResponse::Done { .. }) => {
                        let _ = sqlx::query("UPDATE traffic_limits SET paused_month = NULL WHERE project_id = ?").bind(id).execute(&st.db).await;
                        audit::record(&st.db, Entry { actor: "system", action: "bandwidth.resume", target: name, ip: "", ok: true, detail: "" }).await;
                        alert_once(st, &format!("bw:{name}:{}:resume", p.key), 40 * DAY, name, format!("{name} runs again (bandwidth).")).await;
                    }
                    other => tracing::warn!(?other, "resume {name} failed"),
                }
            }
            continue;
        }
        if gb <= 0 {
            continue;
        }
        let pct = total * 100 / (gb as u64 * GB);
        if over {
            let what = if stop != 0 { " It is paused until the next billing month." } else { "" };
            alert_once(st, &format!("bw:{name}:{}:100", p.key), 40 * DAY, name, format!("{name} used its monthly bandwidth: {} of {gb} GB.{what}", fmt_gb(total))).await;
            if stop != 0 {
                match call(&st.cfg.agent_socket, &AgentCommand::TrafficPause { name: name.clone(), paused: true }).await {
                    Ok(AgentResponse::Done { .. }) => {
                        let _ = sqlx::query("UPDATE traffic_limits SET paused_month = ? WHERE project_id = ?").bind(&p.key).bind(id).execute(&st.db).await;
                        audit::record(&st.db, Entry { actor: "system", action: "bandwidth.pause", target: name, ip: "", ok: true, detail: &format!("{} of {gb} GB", fmt_gb(total)) }).await;
                    }
                    other => tracing::warn!(?other, "pause {name} failed"),
                }
            }
        } else if pct >= 80 {
            alert_once(st, &format!("bw:{name}:{}:80", p.key), 40 * DAY, name, format!("{name} used {pct}% of its monthly bandwidth: {} of {gb} GB.", fmt_gb(total))).await;
        }
    }
}

// ---- API ----

#[derive(Serialize)]
pub struct ProjectUse {
    pub name: String,
    /// "site" or "container"
    pub kind: &'static str,
    pub sent: u64,
    pub limit_gb: u64,
    pub stop: bool,
    pub paused: bool,
}

#[derive(Serialize)]
pub struct Overview {
    pub plan: ServerPlan,
    pub period_start: i64,
    pub period_end: i64,
    pub port_mbps: Option<u32>,
    pub rx: u64,
    pub tx: u64,
    pub today_rx: u64,
    pub today_tx: u64,
    pub daily: Vec<DayRow>,
    pub projects: Vec<ProjectUse>,
}

/// GET /api/traffic: this billing month for the server and every project.
pub async fn overview(State(st): State<AppState>, _u: AuthUser) -> ApiResult<Json<Overview>> {
    let plan = server_plan(&st).await;
    let p = period(now(), plan.reset_day);
    let used = totals(&st, &p).await;
    let daily = daily(&st, 0, &p).await;
    let (today_rx, today_tx) = daily.last().filter(|d| d.ts == now().div_euclid(DAY) * DAY).map(|d| (d.rx, d.tx)).unwrap_or((0, 0));
    let limits: HashMap<i64, (i64, i64, Option<String>)> = sqlx::query_as::<_, (i64, i64, i64, Option<String>)>("SELECT project_id, monthly_gb, stop, paused_month FROM traffic_limits")
        .fetch_all(&st.db)
        .await?
        .into_iter()
        .map(|(id, g, s, pm)| (id, (g, s, pm)))
        .collect();
    let mut projects: Vec<ProjectUse> = names(&st)
        .await
        .into_iter()
        .map(|(id, name)| {
            let (rx, tx) = used.get(&id).copied().unwrap_or((0, 0));
            let (g, s, pm) = limits.get(&id).cloned().unwrap_or((0, 0, None));
            ProjectUse { name, kind: if id < 0 { "container" } else { "site" }, sent: rx + tx, limit_gb: g.max(0) as u64, stop: s != 0, paused: pm.is_some() }
        })
        .collect();
    projects.sort_by(|a, b| b.sent.cmp(&a.sent).then(a.name.cmp(&b.name)));
    let (rx, tx) = used.get(&0).copied().unwrap_or((0, 0));
    Ok(Json(Overview { plan, period_start: p.start_day * DAY, period_end: p.end_day * DAY, port_mbps: port_speed_mbps(), rx, tx, today_rx, today_tx, daily, projects }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanReq {
    pub quota_gb: u64,
    pub reset_day: u32,
}

/// PUT /api/settings/bandwidth: the provider's quota and reset day.
pub async fn put_plan(State(st): State<AppState>, u: AuthUser, Json(r): Json<PlanReq>) -> ApiResult<Json<ServerPlan>> {
    if r.quota_gb > 10_000_000 {
        return Err(ApiError::bad_request("The quota is at most 10,000,000 GB (10 PB). Use 0 for none."));
    }
    if !(1..=28).contains(&r.reset_day) {
        return Err(ApiError::bad_request("The reset day must be 1-28.").hint("For a month that resets on the 29th-31st, pick 28."));
    }
    put_setting(&st, "bandwidth_quota_gb", &r.quota_gb.to_string()).await?;
    put_setting(&st, "bandwidth_reset_day", &r.reset_day.to_string()).await?;
    audit::record(&st.db, Entry { actor: &u.username, action: "bandwidth.plan", target: "server", ip: &u.ip, ok: true, detail: &format!("{} GB, resets on day {}", r.quota_gb, r.reset_day) }).await;
    Ok(Json(ServerPlan { quota_gb: r.quota_gb, reset_day: r.reset_day }))
}

#[derive(Serialize)]
pub struct ProjectView {
    pub limit: Limit,
    pub paused: bool,
    pub sent: u64,
    pub period_start: i64,
    pub period_end: i64,
    pub daily: Vec<DayRow>,
}

async fn project_id(st: &AppState, name: &str, container: bool) -> ApiResult<i64> {
    site::site_name(name).map_err(|_| ApiError::not_found())?;
    let q = if container { "SELECT id FROM containers WHERE name = ?" } else { "SELECT id FROM sites WHERE name = ?" };
    let row: Option<(i64,)> = sqlx::query_as(q).bind(name).fetch_optional(&st.db).await?;
    let (id,) = row.ok_or_else(ApiError::not_found)?;
    Ok(if container { -id } else { id })
}

async fn view(st: &AppState, id: i64) -> ApiResult<ProjectView> {
    let plan = server_plan(st).await;
    let p = period(now(), plan.reset_day);
    let row: Option<(i64, i64, Option<String>)> = sqlx::query_as("SELECT monthly_gb, stop, paused_month FROM traffic_limits WHERE project_id = ?").bind(id).fetch_optional(&st.db).await?;
    let (g, s, pm) = row.unwrap_or((0, 0, None));
    let daily = daily(st, id, &p).await;
    let sent = daily.iter().map(|d| d.rx + d.tx).sum();
    Ok(ProjectView { limit: Limit { monthly_gb: g.max(0) as u64, stop: s != 0 }, paused: pm.is_some(), sent, period_start: p.start_day * DAY, period_end: p.end_day * DAY, daily })
}

async fn put(st: &AppState, u: &AuthUser, name: &str, id: i64, l: Limit) -> ApiResult<Json<ProjectView>> {
    if l.monthly_gb > 1_000_000 {
        return Err(ApiError::bad_request("The monthly limit is at most 1,000,000 GB. Use 0 for no limit."));
    }
    if l.monthly_gb == 0 && l.stop {
        return Err(ApiError::bad_request("Set a monthly limit to pause the project at."));
    }
    sqlx::query("INSERT INTO traffic_limits (project_id, monthly_gb, stop) VALUES (?,?,?) ON CONFLICT(project_id) DO UPDATE SET monthly_gb = excluded.monthly_gb, stop = excluded.stop")
        .bind(id)
        .bind(l.monthly_gb as i64)
        .bind(l.stop as i64)
        .execute(&st.db)
        .await?;
    audit::record(&st.db, Entry { actor: &u.username, action: "bandwidth.limit", target: name, ip: &u.ip, ok: true, detail: &format!("{} GB/month{}", l.monthly_gb, if l.stop { ", pause when reached" } else { "" }) }).await;
    // pause or bring back right away instead of at the next sample
    enforce(st).await;
    Ok(Json(view(st, id).await?))
}

pub async fn get_site(State(st): State<AppState>, _u: AuthUser, Path(name): Path<String>) -> ApiResult<Json<ProjectView>> {
    let id = project_id(&st, &name, false).await?;
    Ok(Json(view(&st, id).await?))
}

pub async fn put_site(State(st): State<AppState>, u: AuthUser, Path(name): Path<String>, Json(l): Json<Limit>) -> ApiResult<Json<ProjectView>> {
    let id = project_id(&st, &name, false).await?;
    put(&st, &u, &name, id, l).await
}

pub async fn get_container(State(st): State<AppState>, _u: AuthUser, Path(name): Path<String>) -> ApiResult<Json<ProjectView>> {
    let id = project_id(&st, &name, true).await?;
    Ok(Json(view(&st, id).await?))
}

pub async fn put_container(State(st): State<AppState>, u: AuthUser, Path(name): Path<String>, Json(l): Json<Limit>) -> ApiResult<Json<ProjectView>> {
    let id = project_id(&st, &name, true).await?;
    put(&st, &u, &name, id, l).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_dates_round_trip() {
        assert_eq!(ymd(0), (1970, 1, 1));
        assert_eq!(days(2024, 2, 29), ymd_days_check(2024, 2, 29));
        for d in [-1000, 0, 19_000, 20_000, 20_515, 30_000] {
            let (y, m, dd) = ymd(d);
            assert_eq!(days(y, m, dd), d);
        }
    }

    fn ymd_days_check(y: i64, m: u32, d: u32) -> i64 {
        let n = days(y, m, d);
        assert_eq!(ymd(n), (y, m, d));
        n
    }

    #[test]
    fn billing_months() {
        let t = |y, m, d| days(y, m, d) * DAY + 3600;
        // reset on the 1st: the calendar month
        let p = period(t(2026, 12, 13), 1);
        assert_eq!((p.start_day, p.end_day, p.key.as_str()), (days(2026, 12, 1), days(2027, 1, 1), "2026-12-01"));
        // reset on the 15th: before it, the period began last month
        let p = period(t(2026, 12, 13), 15);
        assert_eq!((p.start_day, p.end_day), (days(2026, 11, 15), days(2026, 12, 15)));
        let p = period(t(2026, 12, 15), 15);
        assert_eq!((p.start_day, p.end_day), (days(2026, 12, 15), days(2027, 1, 15)));
        // January before the reset day goes back to December
        let p = period(t(2027, 1, 3), 10);
        assert_eq!(p.start_day, days(2026, 12, 10));
        // out of range days are clamped
        assert_eq!(period(t(2026, 3, 1), 0).start_day, days(2026, 3, 1));
        assert_eq!(period(t(2026, 3, 30), 31).start_day, days(2026, 3, 28));
    }
}
