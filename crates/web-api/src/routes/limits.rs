//! Resource limits (Resources tab): presets, RAM guard, live usage, and a
//! background check that alerts on OOM kills, RAM near the limit and disk
//! quota use.

use axum::extract::{Path, Query, State};
use axum::Json;
use nanopanel_core::limits::{self, Preset, ResourceLimits};
use nanopanel_core::protocol::{AgentCommand, AgentResponse, ResourceUsage};
use serde::{Deserialize, Serialize};

use crate::agent_client::call_api;
use crate::audit::{self, Entry};
use crate::auth::AuthUser;
use crate::db::now;
use crate::error::{ApiError, ApiResult};
use crate::routes::sites::{self, SiteView};
use crate::state::AppState;
use crate::telegram;

#[derive(Serialize)]
pub struct Capacity {
    pub ram_total_mb: u64,
    /// Kept free for the OS, web servers, databases and the panel.
    pub reserve_mb: u64,
    /// RAM limits of the other apps added up.
    pub other_apps_mb: u64,
    /// What this project may use at most.
    pub available_mb: u64,
    pub cpu_cores: u64,
    pub other_apps_cpu_percent: u64,
}

#[derive(Serialize)]
pub struct LimitsView {
    pub limits: ResourceLimits,
    pub defaults: ResourceLimits,
    pub presets: Vec<ResourceLimits>,
    pub capacity: Capacity,
    /// PHP sites share OpenLiteSpeed: the RAM limit is per PHP process.
    pub per_process: bool,
}

fn ram_total_mb(st: &AppState) -> u64 {
    if let Some(v) = st.cfg.ram_mb_override {
        return v;
    }
    let mem = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    crate::stats::parse_meminfo(&mem).0 / (1024 * 1024)
}

pub async fn capacity(st: &AppState, exclude: &str) -> ApiResult<Capacity> {
    let names: Vec<(String,)> = sqlx::query_as("SELECT name FROM sites WHERE name != ?").bind(exclude).fetch_all(&st.db).await?;
    let (mut mem, mut cpu) = (0u64, 0u64);
    for (n,) in names {
        let (_, v) = sites::load_pub(st, &n).await?;
        if v.kind.is_app() {
            mem += v.limits.memory_mb as u64;
            cpu += v.limits.cpu_percent as u64;
        }
    }
    let total = ram_total_mb(st);
    let reserve = limits::reserve_mb(total);
    Ok(Capacity {
        ram_total_mb: total,
        reserve_mb: reserve,
        other_apps_mb: mem,
        available_mb: total.saturating_sub(reserve).saturating_sub(mem),
        cpu_cores: std::thread::available_parallelism().map(|n| n.get() as u64).unwrap_or(1),
        other_apps_cpu_percent: cpu,
    })
}

/// Refuse app RAM limits that, added up, eat into the reserve.
pub async fn check_capacity(st: &AppState, name: &str, l: &ResourceLimits) -> ApiResult<()> {
    let c = capacity(st, name).await?;
    if l.memory_mb as u64 > c.available_mb {
        return Err(ApiError::bad_request(format!(
            "Not enough RAM: {} MB asked, {} MB free for apps ({} MB total, {} MB kept for the system, {} MB given to other apps).",
            l.memory_mb, c.available_mb, c.ram_total_mb, c.reserve_mb, c.other_apps_mb
        ))
        .hint("Pick a smaller preset, or lower the RAM limit of another app."));
    }
    Ok(())
}

pub async fn get(State(st): State<AppState>, _u: AuthUser, Path(name): Path<String>) -> ApiResult<Json<LimitsView>> {
    let (_, v) = sites::load_pub(&st, &name).await?;
    Ok(Json(LimitsView {
        defaults: ResourceLimits::default_for(v.kind),
        presets: Preset::ALL.into_iter().map(ResourceLimits::preset).collect(),
        capacity: capacity(&st, &name).await?,
        per_process: v.kind.is_php(),
        limits: v.limits,
    }))
}

pub async fn put(State(st): State<AppState>, user: AuthUser, Path(name): Path<String>, Json(req): Json<ResourceLimits>) -> ApiResult<Json<SiteView>> {
    let (id, v) = sites::load_pub(&st, &name).await?;
    req.validate()?;
    if v.kind.is_app() {
        check_capacity(&st, &name, &req).await?;
    }
    let mut spec = sites::spec_pub(&v);
    spec.limits = Some(req.clone());
    spec.validate()?;
    let r = sites::apply(&st, &spec).await;
    let detail = format!(
        "{:?}: ram {} MB, cpu {}%, tasks {}, disk {} MB",
        req.preset, req.memory_mb, req.cpu_percent, req.tasks, req.disk_mb
    )
    .to_lowercase();
    audit::record(&st.db, Entry { actor: &user.username, action: "limits.change", target: &name, ip: &user.ip, ok: r.is_ok(), detail: &detail }).await;
    r?;
    sqlx::query("UPDATE sites SET limits_json = ?, updated_at = ? WHERE id = ?")
        .bind(serde_json::to_string(&req).unwrap())
        .bind(now())
        .bind(id)
        .execute(&st.db)
        .await?;
    // cron jobs carry the project's limits too
    crate::routes::cron::resync_if_any(&st, &name, id).await;
    Ok(Json(sites::load_pub(&st, &name).await?.1))
}

#[derive(Deserialize)]
pub struct UsageQuery {
    #[serde(default)]
    pub refresh_disk: bool,
}

pub async fn usage(State(st): State<AppState>, _u: AuthUser, Path(name): Path<String>, Query(q): Query<UsageQuery>) -> ApiResult<Json<ResourceUsage>> {
    sites::load_pub(&st, &name).await?;
    match call_api(&st.cfg.agent_socket, &AgentCommand::ResourceUsage { name, refresh_disk: q.refresh_disk }).await? {
        AgentResponse::Usage { usage } => Ok(Json(usage)),
        _ => Err(ApiError::internal("unexpected agent answer")),
    }
}

/// Alerts worth sending for one project, as (key, text).
pub fn alerts_for(v: &SiteView, u: &ResourceUsage, last_oom: u64) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let l = &v.limits;
    if v.kind.is_app() && u.oom_kills > last_oom {
        out.push((format!("{}:oom:{}", v.name, u.oom_kills), format!("{} hit its RAM limit ({} MB) and was restarted.", v.name, l.memory_mb)));
    }
    if v.kind.is_app() && l.memory_mb > 0 && u.memory_bytes >= (l.memory_mb as u64) * 1024 * 1024 * 8 / 10 {
        out.push((format!("{}:ram", v.name), format!("{} uses {} MB of its {} MB RAM limit.", v.name, u.memory_bytes / 1_048_576, l.memory_mb)));
    }
    if let (Some(d), true) = (u.disk_bytes, l.disk_mb > 0) {
        let used_mb = d / 1_048_576;
        if used_mb >= l.disk_mb as u64 {
            out.push((format!("{}:disk100", v.name), format!("{} uses {used_mb} MB, over its {} MB disk quota.", v.name, l.disk_mb)));
        } else if used_mb >= l.disk_mb as u64 * 8 / 10 {
            out.push((format!("{}:disk80", v.name), format!("{} uses {used_mb} MB of its {} MB disk quota.", v.name, l.disk_mb)));
        }
    }
    out
}

/// Every 5 minutes: check each project's use against its limits.
pub async fn check_all(st: &AppState) {
    const REPEAT: i64 = 6 * 3600;
    let Ok(names) = sqlx::query_as::<_, (String,)>("SELECT name FROM sites").fetch_all(&st.db).await else { return };
    for (n,) in names {
        let Ok((_, v)) = sites::load_pub(st, &n).await else { continue };
        let Ok(AgentResponse::Usage { usage }) = crate::agent_client::call(&st.cfg.agent_socket, &AgentCommand::ResourceUsage { name: n.clone(), refresh_disk: false }).await else { continue };
        let oom_key = format!("{n}:oom-count");
        let last_oom = st.alerts_sent.lock().unwrap().get(&oom_key).copied().unwrap_or(0) as u64;
        for (key, text) in alerts_for(&v, &usage, last_oom) {
            let t = now();
            let due = {
                let mut m = st.alerts_sent.lock().unwrap();
                let due = m.get(&key).map(|last| t - last > REPEAT).unwrap_or(true);
                if due {
                    m.insert(key.clone(), t);
                }
                due
            };
            if due {
                audit::record(&st.db, Entry { actor: "system", action: "limits.alert", target: &n, ip: "", ok: false, detail: &text }).await;
                telegram::alert(st, text);
            }
        }
        st.alerts_sent.lock().unwrap().insert(oom_key, usage.oom_kills as i64);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alert_rules() {
        let v = SiteView {
            display_name: String::new(),
            name: "shop".into(),
            kind: nanopanel_core::site::SiteKind::Node,
            kind_label: "Node.js app",
            bot_platform: None,
            php: None,
            www_redirect: false,
            upload_mb: 64,
            max_exec_secs: 60,
            php_memory_mb: 256,
            redis: false,
            staging_of: None,
            stagings: vec![],
            folder: None,
            primary_domain: "x.com".into(),
            domains: vec![],
            linux_user: "np_shop".into(),
            home: "/home/np_shop".into(),
            created_at: 0,
            ssl: false,
            cert_expires_at: None,
            app: None,
            limits: ResourceLimits::preset(Preset::Small),
        };
        let mut u = ResourceUsage { memory_bytes: 100 << 20, disk_bytes: Some(100 << 20), ..Default::default() };
        assert!(alerts_for(&v, &u, 0).is_empty());
        u.memory_bytes = 450 << 20;
        u.oom_kills = 2;
        u.disk_bytes = Some(4200 << 20);
        let a = alerts_for(&v, &u, 1);
        assert_eq!(a.len(), 3, "{a:?}");
        assert!(a[0].0.contains("oom"));
        assert!(a[2].0.ends_with("disk80"));
        assert!(alerts_for(&v, &u, 2).iter().all(|x| !x.0.contains("oom")));
    }
}
