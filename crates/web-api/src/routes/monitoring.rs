//! Monitoring history for charts, and the projects overview.

use axum::extract::{Path, Query, State};
use axum::Json;
use serde::{Deserialize, Serialize};

use crate::auth::AuthUser;
use crate::db::now;
use crate::error::{ApiError, ApiResult};
use crate::monitoring::{self, Latest, Series};
use crate::state::AppState;

#[derive(Deserialize)]
pub struct RangeQuery {
    #[serde(default = "default_range")]
    range: String,
}

fn default_range() -> String {
    "1h".into()
}

fn check(r: &str) -> ApiResult<()> {
    monitoring::range_spec(r).map(|_| ()).ok_or_else(|| ApiError::bad_request("Unknown range. Use 1h, 6h, 24h, 7d or 30d."))
}

pub async fn server(State(st): State<AppState>, _u: AuthUser, Query(q): Query<RangeQuery>) -> ApiResult<Json<Series>> {
    check(&q.range)?;
    Ok(Json(monitoring::series(&st, 0, &q.range).await?))
}

pub async fn site(State(st): State<AppState>, _u: AuthUser, Path(name): Path<String>, Query(q): Query<RangeQuery>) -> ApiResult<Json<Series>> {
    check(&q.range)?;
    // a site, or a container project (stored under its negative id)
    let id = match crate::routes::backups::target(&st, &name).await? {
        (crate::routes::backups::Target::Site(id), _) => id,
        (crate::routes::backups::Target::Container(id), _) => -id,
    };
    Ok(Json(monitoring::series(&st, id, &q.range).await?))
}

#[derive(Serialize)]
pub struct SiteOverview {
    pub name: String,
    pub kind: String,
    pub latest: Option<Latest>,
    /// Totals over the last 24 hours.
    pub requests_24h: i64,
    pub errors_24h: i64,
    pub bytes_24h: i64,
    /// Share of samples in the last 24 hours with the app running (apps only).
    pub uptime_24h: Option<f64>,
}

#[derive(Serialize)]
pub struct Overview {
    pub interval_secs: u64,
    pub sites: Vec<SiteOverview>,
}

pub async fn sites(State(st): State<AppState>, _u: AuthUser) -> ApiResult<Json<Overview>> {
    let rows: Vec<(String, String, i64, i64, i64, Option<f64>)> = sqlx::query_as(
        "SELECT s.name, s.kind, COALESCE(SUM(m.requests), 0), COALESCE(SUM(m.errors), 0), COALESCE(SUM(m.bytes_out), 0), AVG(m.up)
         FROM sites s LEFT JOIN metrics m ON m.site_id = s.id AND m.ts >= ?
         GROUP BY s.id ORDER BY s.name",
    )
    .bind(now() - monitoring::DETAIL_SECS)
    .fetch_all(&st.db)
    .await?;
    // container projects: stored under their negative id
    let crow: Vec<(String, String, String, Option<f64>)> = sqlx::query_as(
        "SELECT c.name, c.mode, c.template, AVG(m.up) FROM containers c LEFT JOIN metrics m ON m.site_id = -c.id AND m.ts >= ? GROUP BY c.id ORDER BY c.name",
    )
    .bind(now() - monitoring::DETAIL_SECS)
    .fetch_all(&st.db)
    .await?;
    let rows: Vec<(String, String, i64, i64, i64, Option<f64>)> =
        rows.into_iter().chain(crow.into_iter().map(|(n, mode, t, up)| (n, if t.is_empty() { mode } else { t }, 0, 0, 0, up))).collect();
    let latest = st.monitor.latest.lock().unwrap().clone();
    Ok(Json(Overview {
        interval_secs: monitoring::interval_secs(&st),
        sites: rows
            .into_iter()
            .map(|(name, kind, requests_24h, errors_24h, bytes_24h, up)| SiteOverview {
                latest: latest.get(&name).cloned(),
                name,
                kind,
                requests_24h,
                errors_24h,
                bytes_24h,
                uptime_24h: up.map(|u| (u * 1000.0).round() / 10.0),
            })
            .collect(),
    }))
}
