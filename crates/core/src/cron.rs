//! Cron jobs per project. They run as systemd timers (not crontab), as the
//! site user, with the project's resource limits and no shell.

use serde::{Deserialize, Serialize};

use crate::validate::ValidationError;

pub const MAX_JOBS: usize = 50;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CronJob {
    /// 1-9999, stable: names the systemd units.
    pub id: u32,
    /// Five cron fields: minute hour day-of-month month day-of-week.
    pub schedule: String,
    /// Program and arguments, no shell (`php artisan schedule:run`).
    pub command: String,
    pub enabled: bool,
    /// Stopped after this many seconds (60-86400).
    pub timeout_secs: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct CronRun {
    pub id: u32,
    /// "running", "success", "failed" or "" (never ran).
    pub last_result: String,
    pub last_run: Option<i64>,
    pub next_run: Option<i64>,
}

fn err<T>(m: impl Into<String>) -> Result<T, ValidationError> {
    Err(ValidationError::Other(m.into()))
}

const DOW: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];

/// Expand one cron field to a sorted list, or None for `*`.
fn field(s: &str, min: u32, max: u32, what: &str, names: Option<&[&str]>) -> Result<Option<Vec<u32>>, ValidationError> {
    if s == "*" {
        return Ok(None);
    }
    let num = |t: &str| -> Result<u32, ValidationError> {
        if let Some(n) = names {
            if let Some(i) = n.iter().position(|x| x.eq_ignore_ascii_case(t)) {
                return Ok(i as u32 + min);
            }
        }
        match t.parse::<u32>() {
            Ok(v) if v >= min && v <= max => Ok(v),
            _ => err(format!("{what}: {t:?} is not between {min} and {max}")),
        }
    };
    let mut out = Vec::new();
    for part in s.split(',') {
        let (range, step) = match part.split_once('/') {
            Some((r, st)) => match st.parse::<u32>() {
                Ok(v) if v >= 1 && v <= max => (r, v),
                _ => return err(format!("{what}: bad step in {part:?}")),
            },
            None => (part, 1),
        };
        let (lo, hi) = if range == "*" {
            (min, max)
        } else if let Some((a, b)) = range.split_once('-') {
            (num(a)?, num(b)?)
        } else {
            let v = num(range)?;
            (v, if part.contains('/') { max } else { v })
        };
        if lo > hi {
            return err(format!("{what}: {part:?} runs backwards"));
        }
        out.extend((lo..=hi).step_by(step as usize));
    }
    out.sort_unstable();
    out.dedup();
    Ok(Some(out))
}

fn list(v: &[u32]) -> String {
    v.iter().map(|x| format!("{x:02}")).collect::<Vec<_>>().join(",")
}

/// Cron schedule to a systemd OnCalendar= value. Shortcuts @hourly, @daily,
/// @weekly, @monthly, @yearly are accepted. Restricting both day-of-month
/// and day-of-week is refused (cron ORs them, systemd ANDs them).
pub fn on_calendar(schedule: &str) -> Result<String, ValidationError> {
    let s = schedule.trim();
    let s = match s {
        "@hourly" => "0 * * * *",
        "@daily" | "@midnight" => "0 0 * * *",
        "@weekly" => "0 0 * * 0",
        "@monthly" => "0 0 1 * *",
        "@yearly" | "@annually" => "0 0 1 1 *",
        other => other,
    };
    if s.len() > 200 || !s.chars().all(|c| c.is_ascii_alphanumeric() || " */,-".contains(c)) {
        return err("the schedule may only use digits, names, * / , and -");
    }
    let f: Vec<&str> = s.split_whitespace().collect();
    if f.len() != 5 {
        return err("the schedule needs 5 fields: minute hour day month weekday (for example */5 * * * *)");
    }
    let min = field(f[0], 0, 59, "minute", None)?;
    let hour = field(f[1], 0, 23, "hour", None)?;
    let dom = field(f[2], 1, 31, "day", None)?;
    let mon = field(f[3], 1, 12, "month", Some(&MONTHS))?;
    // 7 is Sunday, same as 0. Map the value; do not rewrite the text
    // ("1-7" is Monday through Sunday, not a backwards range).
    let dow = field(f[4], 0, 7, "weekday", Some(&DOW))?.map(|mut days| {
        for d in &mut days {
            if *d == 7 {
                *d = 0;
            }
        }
        days.sort_unstable();
        days.dedup();
        days
    });
    if dom.is_some() && dow.is_some() {
        return err("use either a day of the month or a weekday, not both");
    }
    let mut out = String::new();
    if let Some(d) = &dow {
        out += &d.iter().map(|x| DOW[*x as usize]).collect::<Vec<_>>().join(",");
        out.push(' ');
    }
    out += &format!(
        "*-{}-{} {}:{}:00",
        mon.as_deref().map(list).unwrap_or_else(|| "*".into()),
        dom.as_deref().map(list).unwrap_or_else(|| "*".into()),
        hour.as_deref().map(list).unwrap_or_else(|| "*".into()),
        min.as_deref().map(list).unwrap_or_else(|| "*".into()),
    );
    Ok(out)
}

impl CronJob {
    pub fn validate(&self) -> Result<(), ValidationError> {
        if self.id == 0 || self.id > 9999 {
            return err("invalid job id");
        }
        on_calendar(&self.schedule)?;
        if self.command.len() > 1000 {
            return err("the command is too long");
        }
        crate::app::command_words(&self.command).map_err(|e| ValidationError::Other(format!("command: {e}")))?;
        if !(60..=86400).contains(&self.timeout_secs) {
            return err("the time limit must be 1 minute to 24 hours");
        }
        Ok(())
    }
}

pub fn unit_base(site: &str, id: u32) -> String {
    format!("np-{site}-cron-{id}")
}

pub struct CronCtx<'a> {
    pub site: &'a str,
    pub user: &'a str,
    pub home: &'a str,
    pub workdir: &'a str,
    pub path: &'a str,
    /// Program and arguments after `php`/`wp` were mapped.
    pub exec: &'a [String],
    /// Extra read-only paths (runtimes, PHP).
    pub read_only: &'a [String],
    /// Resource limit lines from the project's limits.
    pub limits: &'a [String],
    pub env_file: bool,
}

pub fn render_service(job: &CronJob, c: &CronCtx) -> String {
    let exec = c.exec.iter().map(|a| crate::app::systemd_quote(a)).collect::<Vec<_>>().join(" ");
    let env_file = if c.env_file { format!("EnvironmentFile=-{}/shared/.env\n", c.home) } else { String::new() };
    let ro = if c.read_only.is_empty() { String::new() } else { format!("ReadOnlyPaths={}\n", c.read_only.join(" ")) };
    format!(
        "# Managed by NanoPanel (Cron tab). Do not edit: changes are overwritten.
[Unit]
Description=NanoPanel cron job {id} of {site}

[Service]
Type=oneshot
User={user}
Group={user}
WorkingDirectory={workdir}
{env_file}Environment=PATH={path}
Environment=HOME={home}
ExecStart=/usr/bin/env {exec}
TimeoutStartSec={timeout}
StandardOutput=journal
StandardError=journal
SyslogIdentifier=np-{site}-cron-{id}
Nice=10
{limits}
NoNewPrivileges=yes
PrivateTmp=yes
PrivateDevices=yes
ProtectSystem=strict
ProtectHome=tmpfs
BindPaths={home}
{ro}ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectControlGroups=yes
RestrictSUIDSGID=yes
LockPersonality=yes
RestrictNamespaces=yes
",
        id = job.id,
        site = c.site,
        user = c.user,
        home = c.home,
        workdir = c.workdir,
        path = c.path,
        timeout = job.timeout_secs,
        limits = c.limits.join("\n"),
    )
}

pub fn render_timer(job: &CronJob, site: &str) -> Result<String, ValidationError> {
    Ok(format!(
        "# Managed by NanoPanel (Cron tab). Do not edit: changes are overwritten.
[Unit]
Description=NanoPanel cron job {id} of {site} ({schedule})

[Timer]
OnCalendar={cal}
AccuracySec=1s

[Install]
WantedBy=timers.target
",
        id = job.id,
        schedule = job.schedule.trim(),
        cal = on_calendar(&job.schedule)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schedules() {
        assert_eq!(on_calendar("* * * * *").unwrap(), "*-*-* *:*:00");
        assert_eq!(on_calendar("*/15 * * * *").unwrap(), "*-*-* *:00,15,30,45:00");
        assert_eq!(on_calendar("30 2 * * *").unwrap(), "*-*-* 02:30:00");
        assert_eq!(on_calendar("0 9 * * 1-5").unwrap(), "Mon,Tue,Wed,Thu,Fri *-*-* 09:00:00");
        assert_eq!(on_calendar("0 0 1 */3 *").unwrap(), "*-01,04,07,10-01 00:00:00");
        assert_eq!(on_calendar("0 0 * * 7").unwrap(), "Sun *-*-* 00:00:00");
        assert_eq!(on_calendar("0 0 * * 1-7").unwrap(), "Sun,Mon,Tue,Wed,Thu,Fri,Sat *-*-* 00:00:00");
        assert_eq!(on_calendar("0 0 * * 5-7").unwrap(), "Sun,Fri,Sat *-*-* 00:00:00");
        assert_eq!(on_calendar("0 0 * * 0-7").unwrap(), "Sun,Mon,Tue,Wed,Thu,Fri,Sat *-*-* 00:00:00");
        assert_eq!(on_calendar("0 0 * * */7").unwrap(), "Sun *-*-* 00:00:00");
        assert_eq!(on_calendar("0 0 * * sun,sat").unwrap(), "Sun,Sat *-*-* 00:00:00");
        assert_eq!(on_calendar("@daily").unwrap(), "*-*-* 00:00:00");
        assert_eq!(on_calendar("5 4 * jan mon").unwrap(), "Mon *-01-* 04:05:00");
        for bad in ["* * * *", "60 * * * *", "* 24 * * *", "0 0 1 * 1", "*/0 * * * *", "5-1 * * * *", "* * * * * *", "0 0 * * mon; rm -rf /", "$(id) * * * *"] {
            assert!(on_calendar(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn jobs_and_units() {
        let j = CronJob { id: 3, schedule: "*/5 * * * *".into(), command: "php artisan schedule:run".into(), enabled: true, timeout_secs: 600 };
        assert!(j.validate().is_ok());
        assert!(CronJob { command: "php a.php; rm -rf /".into(), ..j.clone() }.validate().is_err());
        assert!(CronJob { command: "/bin/sh -c x".into(), ..j.clone() }.validate().is_err());
        assert!(CronJob { timeout_secs: 5, ..j.clone() }.validate().is_err());
        let exec = vec!["/usr/local/lsws/lsphp83/bin/lsphp".to_string(), "artisan".into(), "a b$c".into()];
        let s = render_service(
            &j,
            &CronCtx { site: "shop", user: "np_shop", home: "/home/np_shop", workdir: "/home/np_shop/app", path: "/usr/bin:/bin", exec: &exec, read_only: &[], limits: &["MemoryMax=256M".into()], env_file: false },
        );
        assert!(s.contains("ExecStart=/usr/bin/env \"/usr/local/lsws/lsphp83/bin/lsphp\" \"artisan\" \"a b$$c\""), "{s}");
        assert!(s.contains("User=np_shop") && s.contains("MemoryMax=256M") && s.contains("TimeoutStartSec=600"));
        assert!(render_timer(&j, "shop").unwrap().contains("OnCalendar=*-*-* *:00,05,10,15,20,25,30,35,40,45,50,55:00"));
    }
}
