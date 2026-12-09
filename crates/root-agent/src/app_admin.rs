//! Admin sign-in and password reset for Laravel, Node.js and Python
//! projects (see nanopanel_core::admin).

use std::fs;

use nanopanel_core::admin::{self, AdminAction};
use nanopanel_core::files::FileOp;
use nanopanel_core::site::{SiteKind, SiteSpec};

use crate::host::{Host, Input};
use crate::sites::{self, Paths, R};

const LARAVEL_SCRIPT: &str = include_str!("laravel_admin.php");

fn spec_of(paths: &Paths, name: &str) -> R<SiteSpec> {
    nanopanel_core::site::site_name(name).map_err(|e| e.to_string())?;
    let spec = sites::load_specs(paths).into_iter().find(|s| s.name == name).ok_or("site not found")?;
    match spec.kind {
        SiteKind::Laravel | SiteKind::Node | SiteKind::Python => Ok(spec),
        SiteKind::Wordpress => Err("use the WordPress tab for WordPress".into()),
        _ => Err("this kind of project has no admin area".into()),
    }
}

/// The helper script lives in the runtimes folder (root-owned, read-only
/// for site users).
fn laravel_script(paths: &Paths) -> R<std::path::PathBuf> {
    fs::create_dir_all(&paths.runtimes).map_err(|e| format!("runtimes dir: {e}"))?;
    let p = paths.runtimes.join("nanopanel-laravel-admin.php");
    if fs::read_to_string(&p).ok().as_deref() != Some(LARAVEL_SCRIPT) {
        sites::write_atomic(&p, LARAVEL_SCRIPT, 0o644)?;
    }
    Ok(p)
}

fn laravel(host: &dyn Host, paths: &Paths, spec: &SiteSpec, input: serde_json::Value) -> R<String> {
    let php = crate::wordpress::php_cli_pub(paths, spec)?;
    let script = laravel_script(paths)?;
    let dir = paths.home_root.join(spec.linux_user()).join("app");
    let argv = vec![php.to_string_lossy().into_owned(), script.to_string_lossy().into_owned()];
    let (ok, out) = crate::wordpress::run_captured(host, paths, spec, argv, dir, vec![], Some(input.to_string()))?;
    if !ok {
        return Err(if out.is_empty() { "the Laravel helper failed".into() } else { out });
    }
    Ok(out)
}

pub fn run(host: &dyn Host, paths: &Paths, name: &str, action: &AdminAction) -> R<String> {
    action.validate().map_err(|e| e.to_string())?;
    let spec = spec_of(paths, name)?;
    match action {
        AdminAction::ListUsers => match spec.kind {
            SiteKind::Laravel => laravel(host, paths, &spec, serde_json::json!({ "action": "list" })),
            _ => Err("listing users needs Laravel; for this app type the admin user name".into()),
        },
        AdminAction::ResetPassword { user, password, command } => match spec.kind {
            SiteKind::Laravel => laravel(host, paths, &spec, serde_json::json!({ "action": "reset", "user": user, "password": password })),
            _ => {
                let cmd = command.as_deref().filter(|c| !c.trim().is_empty()).ok_or("set the password reset command for this app first")?;
                let (ok, out) = crate::apps::run_admin_command(host, paths, &spec, cmd, vec![("NANOPANEL_ADMIN_USER".into(), user.clone())], format!("{password}\n"))?;
                if !ok {
                    return Err(if out.is_empty() { "the reset command failed".into() } else { out });
                }
                Ok(if out.is_empty() { format!("Password changed for {user}.") } else { out })
            }
        },
        AdminAction::ArmLogin { user, token_hash } => {
            let home = paths.home_root.join(spec.linux_user());
            let (uid, gid) = host.user_ids(&spec.linux_user()).ok_or("site user not found")?;
            if !home.join(".nanopanel").is_dir() {
                let o = host.fsop(uid, gid, &home, &FileOp::Mkdir { path: ".nanopanel".into() }, Input::None, None).map_err(|e| format!("file helper: {e}"))?;
                if !o.ok {
                    return Err(format!(".nanopanel: {}", o.stderr.trim()));
                }
            }
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            crate::redis::user_write(host, name, &home, admin::LOGIN_FILE, &admin::login_record(token_hash, user, now))?;
            Ok("ready".into())
        }
    }
}
