//! Monitoring: a sample of the server and every project every 30 seconds,
//! kept for 24 hours, rolled up into hourly rows kept for 30 days. The same
//! loop sends Telegram alerts for a full disk, a crashed or failed app, a
//! container killed for memory or held back by its CPU limit, and a failed
//! system service. Container projects are stored under their negative id
//! (sites use their id, the server 0).

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

use nanopanel_core::protocol::{AgentCommand, AgentResponse, ManagedService, ServiceState, SiteSample};
use serde::Serialize;

use crate::agent_client::call;
use crate::audit::{self, Entry};
use crate::db::now;
use crate::state::AppState;
use crate::stats;
use crate::telegram;

pub const DETAIL_SECS: i64 = 24 * 3600;
pub const HOURLY_SECS: i64 = 30 * 24 * 3600;
/// Server disk use that triggers an alert, in percent.
pub const DISK_ALERT_PCT: u64 = 90;

#[derive(Default)]
struct Prev {
    at: Option<Instant>,
    cpu: Option<(u64, u64)>,
    net: Option<(u64, u64)>,
    site_cpu: HashMap<String, u64>,
    restarts: HashMap<String, u64>,
    failed: HashMap<String, bool>,
    ooms: HashMap<String, u64>,
    cpu_periods: HashMap<String, (u64, u64)>,
    services: HashMap<String, ServiceState>,
    rolled_hour: i64,
    /// Bytes each project's user had sent at the last sample.
    net_out: HashMap<String, u64>,
}

/// Latest sample of one project, for the overview table.
#[derive(Debug, Clone, Serialize)]
pub struct Latest {
    pub name: String,
    pub cpu: f64,
    pub memory_bytes: u64,
    pub disk_bytes: Option<u64>,
    pub tasks: u64,
    pub app_state: Option<ServiceState>,
    pub restarts: u64,
    pub since: Option<i64>,
    pub at: i64,
}

#[derive(Default)]
pub struct Monitor {
    prev: Mutex<Prev>,
    pub latest: Mutex<HashMap<String, Latest>>,
}

/// What a sample changed that is worth an alert.
#[derive(Debug, PartialEq)]
pub enum Event {
    Crashed { name: String, restarts: u64 },
    Failed { name: String },
    Recovered { name: String },
    OutOfMemory { name: String, kills: u64 },
    Throttled { name: String, percent: u64 },
}

/// Share of CPU periods held back by the limit that is worth an alert.
pub const THROTTLE_ALERT_PCT: u64 = 50;

/// Container numbers: new OOM kills, and most CPU periods throttled.
pub fn container_events(s: &SiteSample, prev_oom: Option<u64>, prev_cpu: Option<(u64, u64)>) -> Vec<Event> {
    let mut out = Vec::new();
    if let Some(p) = prev_oom {
        if s.oom_kills > p {
            out.push(Event::OutOfMemory { name: s.name.clone(), kills: s.oom_kills - p });
        }
    }
    if let Some((p0, t0)) = prev_cpu {
        let periods = s.cpu_periods.saturating_sub(p0);
        let throttled = s.cpu_throttled.saturating_sub(t0);
        // at least 10 periods (one second of a 100 ms period) of work
        if periods >= 10 && throttled * 100 / periods >= THROTTLE_ALERT_PCT {
            out.push(Event::Throttled { name: s.name.clone(), percent: throttled * 100 / periods });
        }
    }
    out
}

/// Compare an app's new sample with the previous one.
pub fn app_events(s: &SiteSample, prev_restarts: Option<u64>, was_failed: bool) -> Vec<Event> {
    let mut out = Vec::new();
    let Some(state) = s.app_state else { return out };
    if let Some(p) = prev_restarts {
        if s.restarts > p {
            out.push(Event::Crashed { name: s.name.clone(), restarts: s.restarts });
        }
    }
    let failed = state == ServiceState::Failed;
    if failed && !was_failed {
        out.push(Event::Failed { name: s.name.clone() });
    } else if was_failed && state == ServiceState::Active {
        out.push(Event::Recovered { name: s.name.clone() });
    }
    out
}

fn alert_text(e: &Event) -> String {
    match e {
        Event::Crashed { name, restarts } => format!("{name} crashed and was restarted by systemd ({restarts} restarts since it was started)."),
        Event::Failed { name } => format!("{name} is down: its service failed and systemd gave up restarting it. Open Logs to see why."),
        Event::Recovered { name } => format!("{name} is running again."),
        Event::OutOfMemory { name, kills } => format!("{name}: {kills} process(es) in its containers ran out of memory and were killed. Raise its RAM limit on the Resources tab or check Logs."),
        Event::Throttled { name, percent } => format!("{name} is held back by its CPU limit ({percent}% of the time). Raise its CPU limit on the Resources tab if it is slow."),
    }
}

/// Sends an alert unless the same key was sent within `repeat` seconds.
pub(crate) async fn alert_once(st: &AppState, key: &str, repeat: i64, target: &str, text: String) {
    let t = now();
    let due = {
        let mut m = st.alerts_sent.lock().unwrap();
        let due = m.get(key).map(|last| t - last > repeat).unwrap_or(true);
        if due {
            m.insert(key.to_string(), t);
        }
        due
    };
    if due {
        audit::record(&st.db, Entry { actor: "system", action: "monitor.alert", target, ip: "", ok: false, detail: &text }).await;
        telegram::alert(st, text);
    }
}

pub fn interval_secs(st: &AppState) -> u64 {
    st.cfg.metrics_interval_secs.unwrap_or(30).clamp(1, 300)
}

/// One sample. The first call only remembers counters.
pub async fn tick(st: &AppState) {
    let t = now();
    let now_i = Instant::now();
    let cpu = stats::read_cpu_times();
    let net = stats::read_net_bytes();
    let snap = st.stats.snapshot();
    let samples = match call(&st.cfg.agent_socket, &AgentCommand::MetricsSample).await {
        Ok(AgentResponse::Samples { samples }) => samples,
        _ => Vec::new(),
    };
    let mut ids: HashMap<String, i64> = sqlx::query_as::<_, (String, i64)>("SELECT name, id FROM sites").fetch_all(&st.db).await.unwrap_or_default().into_iter().collect();
    let containers: Vec<(String, i64)> = sqlx::query_as("SELECT name, id FROM containers").fetch_all(&st.db).await.unwrap_or_default();
    ids.extend(containers.into_iter().map(|(n, id)| (n, -id)));

    let mut events = Vec::new();
    let mut rows = Vec::new();
    // bytes since the last sample: (project id, received, sent); 0 = server
    let mut traffic: Vec<(i64, u64, u64)> = Vec::new();
    {
        let mut p = st.monitor.prev.lock().unwrap();
        let dt = p.at.map(|a| now_i.duration_since(a).as_secs_f64()).filter(|d| *d > 0.5);
        if let Some(dt) = dt {
            let cpu_pct = match (p.cpu, cpu) {
                (Some((i0, t0)), Some((i1, t1))) if t1 > t0 => (1.0 - i1.saturating_sub(i0) as f64 / (t1 - t0) as f64) * 100.0,
                _ => snap.cpu_percent,
            };
            let (rx, tx) = match (p.net, net) {
                (Some((r0, t0)), Some((r1, t1))) => (r1.saturating_sub(r0) as f64 / dt, t1.saturating_sub(t0) as f64 / dt),
                _ => (0.0, 0.0),
            };
            if let (Some((r0, t0)), Some((r1, t1))) = (p.net, net) {
                // counters only go down if a card was removed: count from 0
                let d = |a: u64, b: u64| if b >= a { b - a } else { b };
                traffic.push((0, d(r0, r1), d(t0, t1)));
            }
            rows.push(Row { site_id: 0, cpu: cpu_pct.clamp(0.0, 100.0), mem: snap.mem_used as i64, disk: Some(snap.disk_used as i64), net_rx: rx, net_tx: tx, load1: snap.load[0], ..Default::default() });
        }
        let mut latest = st.monitor.latest.lock().unwrap();
        latest.retain(|k, _| ids.contains_key(k));
        for s in &samples {
            let Some(&id) = ids.get(&s.name) else { continue };
            let cpu = match (dt, p.site_cpu.get(&s.name)) {
                (Some(dt), Some(&c0)) => s.cpu_usec.saturating_sub(c0) as f64 / (dt * 1e6) * 100.0,
                _ => 0.0,
            };
            let cpu = (cpu * 10.0).round() / 10.0;
            let was_failed = p.failed.get(&s.name).copied().unwrap_or(false);
            events.extend(app_events(s, p.restarts.get(&s.name).copied(), was_failed));
            if id < 0 {
                events.extend(container_events(s, p.ooms.get(&s.name).copied(), p.cpu_periods.get(&s.name).copied()));
                p.ooms.insert(s.name.clone(), s.oom_kills);
                p.cpu_periods.insert(s.name.clone(), (s.cpu_periods, s.cpu_throttled));
            }
            p.site_cpu.insert(s.name.clone(), s.cpu_usec);
            // what the project sent: Nginx responses since the last sample,
            // plus its user's outbound bytes (a smaller counter = reloaded)
            let out_delta = match (s.net_out, p.net_out.get(&s.name)) {
                (Some(now_b), Some(&before)) => if now_b >= before { now_b - before } else { now_b },
                _ => 0,
            };
            match s.net_out {
                Some(b) => {
                    p.net_out.insert(s.name.clone(), b);
                }
                None => {
                    p.net_out.remove(&s.name);
                }
            }
            if dt.is_some() {
                traffic.push((id, 0, s.bytes_out + out_delta));
            }
            if s.app_state.is_some() {
                p.restarts.insert(s.name.clone(), s.restarts);
            } else {
                p.restarts.remove(&s.name);
            }
            p.failed.insert(s.name.clone(), s.app_state == Some(ServiceState::Failed));
            latest.insert(s.name.clone(), Latest { name: s.name.clone(), cpu, memory_bytes: s.memory_bytes, disk_bytes: s.disk_bytes, tasks: s.tasks, app_state: s.app_state, restarts: s.restarts, since: s.since, at: t });
            if dt.is_some() {
                rows.push(Row {
                    site_id: id,
                    cpu,
                    mem: s.memory_bytes as i64,
                    disk: s.disk_bytes.map(|d| d as i64),
                    tasks: s.tasks as i64,
                    requests: s.requests as i64,
                    bytes_out: s.bytes_out as i64,
                    errors: s.errors_5xx as i64,
                    up: s.app_state.map(|a| matches!(a, ServiceState::Active | ServiceState::Activating) as i64),
                    ..Default::default()
                });
            }
        }
        p.at = Some(now_i);
        p.cpu = cpu;
        p.net = net;
    }

    for r in rows {
        let _ = sqlx::query("INSERT INTO metrics (ts, site_id, cpu, mem, disk, net_rx, net_tx, load1, tasks, requests, bytes_out, errors, up) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?)")
            .bind(t).bind(r.site_id).bind(r.cpu).bind(r.mem).bind(r.disk).bind(r.net_rx).bind(r.net_tx).bind(r.load1).bind(r.tasks).bind(r.requests).bind(r.bytes_out).bind(r.errors).bind(r.up)
            .execute(&st.db)
            .await;
    }

    crate::traffic::record(st, t, &traffic).await;
    crate::traffic::enforce(st).await;
    crate::routes::security::tick(st).await;

    for e in events {
        let (key, name, repeat) = match &e {
            Event::Crashed { name, .. } => (format!("{name}:crash"), name.clone(), 1800),
            Event::Failed { name } => (format!("{name}:down"), name.clone(), 0),
            Event::Recovered { name } => (format!("{name}:up"), name.clone(), 0),
            Event::OutOfMemory { name, .. } => (format!("{name}:oom"), name.clone(), 1800),
            Event::Throttled { name, .. } => (format!("{name}:throttled"), name.clone(), 6 * 3600),
        };
        alert_once(st, &key, repeat, &name, alert_text(&e)).await;
    }

    if snap.disk_total > 0 && snap.disk_used * 100 / snap.disk_total >= DISK_ALERT_PCT {
        let pct = snap.disk_used * 100 / snap.disk_total;
        alert_once(st, "server:disk90", 6 * 3600, "server", format!("The server disk is {pct}% full ({} GB free).", (snap.disk_total - snap.disk_used) / 1_000_000_000)).await;
    }

    check_services(st).await;
    rollup_if_due(st, t).await;
}

async fn check_services(st: &AppState) {
    for svc in ManagedService::ALL {
        let Ok(AgentResponse::ServiceStatus { state, .. }) = call(&st.cfg.agent_socket, &AgentCommand::ServiceStatus { service: svc }).await else { continue };
        let key = format!("{svc:?}");
        let prev = st.monitor.prev.lock().unwrap().services.insert(key.clone(), state);
        if state == ServiceState::Failed && prev.is_some_and(|p| p != ServiceState::Failed) {
            alert_once(st, &format!("svc:{key}"), 0, svc.unit(), format!("System service {} failed. Open Home to check it.", svc.unit())).await;
        } else if prev == Some(ServiceState::Failed) && state == ServiceState::Active {
            alert_once(st, &format!("svc:{key}:up"), 0, svc.unit(), format!("System service {} is running again.", svc.unit())).await;
        }
    }
}

#[derive(Default)]
struct Row {
    site_id: i64,
    cpu: f64,
    mem: i64,
    disk: Option<i64>,
    net_rx: f64,
    net_tx: f64,
    load1: f64,
    tasks: i64,
    requests: i64,
    bytes_out: i64,
    errors: i64,
    up: Option<i64>,
}

async fn rollup_if_due(st: &AppState, t: i64) {
    let hour = t / 3600 * 3600;
    {
        let mut p = st.monitor.prev.lock().unwrap();
        if p.rolled_hour == hour {
            return;
        }
        p.rolled_hour = hour;
    }
    rollup(st, hour).await;
    crate::traffic::prune(st).await;
}

/// Hourly rows for the two whole hours before `hour`, then old rows go.
pub async fn rollup(st: &AppState, hour: i64) {
    let _ = sqlx::query(
        "INSERT OR REPLACE INTO metrics_hourly (ts, site_id, cpu, mem, disk, net_rx, net_tx, load1, tasks, requests, bytes_out, errors, up)
         SELECT (ts / 3600) * 3600, site_id, AVG(cpu), CAST(AVG(mem) AS INTEGER), MAX(disk), AVG(net_rx), AVG(net_tx), AVG(load1),
                CAST(ROUND(AVG(tasks)) AS INTEGER), SUM(requests), SUM(bytes_out), SUM(errors), MIN(up)
         FROM metrics WHERE ts >= ? AND ts < ? GROUP BY 1, site_id",
    )
    .bind(hour - 7200)
    .bind(hour)
    .execute(&st.db)
    .await;
    let _ = sqlx::query("DELETE FROM metrics WHERE ts < ?").bind(hour - DETAIL_SECS - 3600).execute(&st.db).await;
    let _ = sqlx::query("DELETE FROM metrics_hourly WHERE ts < ?").bind(hour - HOURLY_SECS).execute(&st.db).await;
}

/// Points of one chart range, as columns. Rates: requests and errors per
/// minute, bytes per second.
#[derive(Debug, Default, Serialize)]
pub struct Series {
    pub range: String,
    pub step: i64,
    pub ts: Vec<i64>,
    pub cpu: Vec<f64>,
    pub mem: Vec<f64>,
    pub disk: Vec<Option<f64>>,
    pub net_rx: Vec<f64>,
    pub net_tx: Vec<f64>,
    pub load1: Vec<f64>,
    pub tasks: Vec<f64>,
    pub requests: Vec<f64>,
    pub bandwidth: Vec<f64>,
    pub errors: Vec<f64>,
    pub up: Vec<Option<f64>>,
}

/// (table, seconds back, bucket size)
pub fn range_spec(range: &str) -> Option<(&'static str, i64, i64)> {
    Some(match range {
        "1h" => ("metrics", 3600, 30),
        "6h" => ("metrics", 6 * 3600, 120),
        "24h" => ("metrics", DETAIL_SECS, 300),
        "7d" => ("metrics_hourly", 7 * 24 * 3600, 3600),
        "30d" => ("metrics_hourly", HOURLY_SECS, 3 * 3600),
        _ => return None,
    })
}

type PointRow = (i64, f64, f64, Option<f64>, f64, f64, f64, f64, f64, f64, f64, Option<f64>);

pub async fn series(st: &AppState, site_id: i64, range: &str) -> Result<Series, sqlx::Error> {
    let Some((table, back, step)) = range_spec(range) else { return Ok(Series::default()) };
    // hourly rows hold an hour's counts; samples hold one interval's
    let sql = format!(
        "SELECT (ts / {step}) * {step} AS b, AVG(cpu), AVG(mem), CAST(MAX(disk) AS REAL), AVG(net_rx), AVG(net_tx), AVG(load1), AVG(tasks),
                SUM(requests) * 60.0 / {step}, SUM(bytes_out) * 1.0 / {step}, SUM(errors) * 60.0 / {step}, AVG(up)
         FROM {table} WHERE site_id = ? AND ts >= ? GROUP BY b ORDER BY b"
    );
    let rows: Vec<PointRow> = sqlx::query_as(&sql).bind(site_id).bind(now() - back).fetch_all(&st.db).await?;
    let mut s = Series { range: range.to_string(), step, ..Default::default() };
    let r1 = |v: f64| (v * 10.0).round() / 10.0;
    for r in rows {
        s.ts.push(r.0);
        s.cpu.push(r1(r.1));
        s.mem.push(r.2.round());
        s.disk.push(r.3);
        s.net_rx.push(r.4.round());
        s.net_tx.push(r.5.round());
        s.load1.push((r.6 * 100.0).round() / 100.0);
        s.tasks.push(r1(r.7));
        s.requests.push((r.8 * 100.0).round() / 100.0);
        s.bandwidth.push(r.9.round());
        s.errors.push((r.10 * 100.0).round() / 100.0);
        s.up.push(r.11);
    }
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn container_oom_and_throttling_raise_events() {
        let s = SiteSample { name: "flow".into(), oom_kills: 3, cpu_periods: 1100, cpu_throttled: 700, ..Default::default() };
        // first sample only remembers
        assert!(container_events(&s, None, None).is_empty());
        assert_eq!(
            container_events(&s, Some(1), Some((1000, 640))),
            vec![Event::OutOfMemory { name: "flow".into(), kills: 2 }, Event::Throttled { name: "flow".into(), percent: 60 }]
        );
        // nothing new: no events; a little throttling is normal
        assert!(container_events(&s, Some(3), Some((1000, 680))).is_empty());
        // too few periods to judge
        assert!(container_events(&s, Some(3), Some((1095, 600))).is_empty());
        assert!(alert_text(&Event::OutOfMemory { name: "flow".into(), kills: 2 }).contains("RAM limit"));
    }

    fn app(state: ServiceState, restarts: u64) -> SiteSample {
        SiteSample { name: "api".into(), app_state: Some(state), restarts, ..Default::default() }
    }

    #[test]
    fn app_alert_rules() {
        // first sample: nothing to compare with
        assert!(app_events(&app(ServiceState::Active, 3), None, false).is_empty());
        assert_eq!(app_events(&app(ServiceState::Active, 4), Some(3), false), vec![Event::Crashed { name: "api".into(), restarts: 4 }]);
        // a deploy switches units and the counter starts again: no alert
        assert!(app_events(&app(ServiceState::Active, 0), Some(4), false).is_empty());
        assert_eq!(app_events(&app(ServiceState::Failed, 0), Some(0), false), vec![Event::Failed { name: "api".into() }]);
        assert!(app_events(&app(ServiceState::Failed, 0), Some(0), true).is_empty());
        assert_eq!(app_events(&app(ServiceState::Active, 0), Some(0), true), vec![Event::Recovered { name: "api".into() }]);
        // stopped on purpose is not "down"
        assert!(app_events(&app(ServiceState::Inactive, 0), Some(0), false).is_empty());
        // static sites have no app state
        assert!(app_events(&SiteSample { name: "s".into(), ..Default::default() }, None, false).is_empty());
    }

    #[test]
    fn ranges() {
        assert_eq!(range_spec("1h"), Some(("metrics", 3600, 30)));
        assert_eq!(range_spec("30d").unwrap().0, "metrics_hourly");
        assert!(range_spec("1y").is_none());
    }
}
