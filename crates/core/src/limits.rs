//! Resource limits per project (docs/PLAN.md section 6): presets, typed
//! values with ranges, the systemd drop-in for apps, and OLS values for PHP.

use serde::{Deserialize, Serialize};

use crate::site::SiteKind;
use crate::validate::ValidationError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Preset {
    Tiny,
    Small,
    Medium,
    Large,
    Unlimited,
    Custom,
}

impl Preset {
    pub const ALL: [Preset; 5] = [Preset::Tiny, Preset::Small, Preset::Medium, Preset::Large, Preset::Unlimited];
}

/// 0 means "no limit" for memory, CPU, processes and disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResourceLimits {
    pub preset: Preset,
    /// Hard RAM limit (MemoryMax); the soft limit (MemoryHigh) is 90% of it.
    /// For PHP sites: the hard limit per PHP process.
    pub memory_mb: u32,
    /// 100 = one full CPU core.
    pub cpu_percent: u32,
    /// Max processes/threads (TasksMax). For PHP: max PHP processes.
    pub tasks: u32,
    /// Open files (LimitNOFILE).
    pub nofile: u32,
    /// Disk weight 1-10000 (IOWeight), 100 is the system default.
    pub io_weight: u32,
    /// Soft disk quota for the project folder; alert only.
    pub disk_mb: u32,
    /// Limits for install/build steps of a deploy.
    pub build_memory_mb: u32,
    pub build_cpu_percent: u32,
    pub build_timeout_secs: u32,
}

impl ResourceLimits {
    pub fn preset(p: Preset) -> ResourceLimits {
        let (memory_mb, cpu_percent, tasks, nofile, disk_mb) = match p {
            Preset::Tiny => (256, 25, 64, 4096, 1024),
            Preset::Small | Preset::Custom => (512, 50, 256, 16384, 5120),
            Preset::Medium => (1024, 100, 512, 65536, 10240),
            Preset::Large => (2048, 200, 1024, 65536, 20480),
            Preset::Unlimited => (0, 0, 0, 65536, 0),
        };
        ResourceLimits {
            preset: p,
            memory_mb,
            cpu_percent,
            tasks,
            nofile,
            io_weight: 100,
            disk_mb,
            build_memory_mb: 1024,
            build_cpu_percent: 100,
            build_timeout_secs: 900,
        }
    }

    /// Defaults: bots Tiny, Node/Python Small, WordPress/Laravel Medium, static Small.
    pub fn default_for(kind: SiteKind) -> ResourceLimits {
        match kind {
            SiteKind::Bot => Self::preset(Preset::Tiny),
            SiteKind::Wordpress | SiteKind::Laravel | SiteKind::Compose => Self::preset(Preset::Medium),
            // AI agents (n8n, OpenClaw) use close to 1 GB while starting
            SiteKind::Agent => Self::preset(Preset::Large),
            // building a Rust app on the server needs far more than the default build limits
            SiteKind::Rust => ResourceLimits { build_memory_mb: 3072, build_cpu_percent: 200, build_timeout_secs: 3600, ..Self::preset(Preset::Small) },
            _ => Self::preset(Preset::Small),
        }
    }

    pub fn validate(&self) -> Result<(), ValidationError> {
        let bad = |m: &str| Err(ValidationError::Other(m.into()));
        if self.memory_mb != 0 && !(32..=1_048_576).contains(&self.memory_mb) {
            return bad("RAM limit must be 32 MB or more (or 0 for no limit)");
        }
        if self.cpu_percent != 0 && !(5..=12_800).contains(&self.cpu_percent) {
            return bad("CPU limit must be 5% or more (100% = one core), or 0 for no limit");
        }
        if self.tasks != 0 && !(8..=100_000).contains(&self.tasks) {
            return bad("process limit must be 8 or more (or 0 for no limit)");
        }
        if !(256..=1_048_576).contains(&self.nofile) {
            return bad("open files must be 256-1048576");
        }
        if !(1..=10_000).contains(&self.io_weight) {
            return bad("disk weight must be 1-10000");
        }
        if self.disk_mb != 0 && !(100..=100_000_000).contains(&self.disk_mb) {
            return bad("disk quota must be 100 MB or more (or 0 for none)");
        }
        if !(128..=1_048_576).contains(&self.build_memory_mb) {
            return bad("build RAM must be 128 MB or more");
        }
        if !(5..=12_800).contains(&self.build_cpu_percent) {
            return bad("build CPU must be 5% or more");
        }
        if !(60..=7200).contains(&self.build_timeout_secs) {
            return bad("build timeout must be 1-120 minutes");
        }
        Ok(())
    }

    /// Soft RAM limit in MB (MemoryHigh), 90% of the hard one.
    pub fn memory_high_mb(&self) -> u32 {
        self.memory_mb * 9 / 10
    }

    /// systemd properties for an app unit, as `Key=Value`. Also passed to
    /// `systemctl set-property --runtime` to apply without a restart.
    pub fn systemd_properties(&self) -> Vec<String> {
        let inf = |v: u32, s: String| if v == 0 { "infinity".to_string() } else { s };
        vec![
            format!("MemoryMax={}", inf(self.memory_mb, format!("{}M", self.memory_mb))),
            format!("MemoryHigh={}", inf(self.memory_mb, format!("{}M", self.memory_high_mb()))),
            "MemorySwapMax=0".to_string(),
            // an empty CPUQuota= removes the limit
            format!("CPUQuota={}", if self.cpu_percent == 0 { String::new() } else { format!("{}%", self.cpu_percent) }),
            format!("TasksMax={}", inf(self.tasks, self.tasks.to_string())),
            format!("IOWeight={}", self.io_weight),
        ]
    }

    /// Drop-in file for `np-<name>-{a,b}.service.d/50-limits.conf`.
    pub fn render_dropin(&self) -> String {
        let mut s = String::from("# Managed by NanoPanel (Resources tab). Do not edit.\n[Service]\n");
        for p in self.systemd_properties() {
            s += &p;
            s.push('\n');
        }
        s += &format!("LimitNOFILE={}\n", self.nofile);
        s
    }

    /// PHP processes for an OLS site: from the process limit, 2-50.
    pub fn php_children(&self) -> u32 {
        if self.tasks == 0 { 35 } else { (self.tasks / 50).clamp(2, 50) }
    }
}

/// RAM kept free for the OS, Nginx, OLS, MariaDB and the panel:
/// 25% of the total, between 256 MB and 2 GB.
pub fn reserve_mb(total_mb: u64) -> u64 {
    (total_mb / 4).clamp(256, 2048)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_are_valid() {
        for p in Preset::ALL {
            ResourceLimits::preset(p).validate().unwrap();
        }
        assert_eq!(ResourceLimits::default_for(SiteKind::Bot).memory_mb, 256);
        assert_eq!(ResourceLimits::default_for(SiteKind::Wordpress).preset, Preset::Medium);
    }

    #[test]
    fn ranges() {
        let mut l = ResourceLimits::preset(Preset::Small);
        l.memory_mb = 10;
        assert!(l.validate().is_err());
        l.memory_mb = 0;
        assert!(l.validate().is_ok());
        l.cpu_percent = 1;
        assert!(l.validate().is_err());
        let mut l = ResourceLimits::preset(Preset::Small);
        l.build_timeout_secs = 5;
        assert!(l.validate().is_err());
    }

    #[test]
    fn dropin() {
        let d = ResourceLimits::preset(Preset::Tiny).render_dropin();
        assert!(d.contains("MemoryMax=256M\n"));
        assert!(d.contains("MemoryHigh=230M\n"));
        assert!(d.contains("CPUQuota=25%\n"));
        assert!(d.contains("TasksMax=64\n"));
        assert!(d.contains("LimitNOFILE=4096\n"));
        let u = ResourceLimits::preset(Preset::Unlimited).render_dropin();
        assert!(u.contains("MemoryMax=infinity\n"));
        assert!(u.contains("CPUQuota=\n"));
        assert!(u.contains("TasksMax=infinity\n"));
    }

    #[test]
    fn reserve() {
        assert_eq!(reserve_mb(1024), 256);
        assert_eq!(reserve_mb(4096), 1024);
        assert_eq!(reserve_mb(65536), 2048);
    }
}
