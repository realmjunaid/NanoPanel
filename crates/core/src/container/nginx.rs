//! Nginx locations for container projects: proxy to the 127.0.0.1 port.
//! AI agent dashboards are only reachable with the panel-generated login
//! (HTTP basic auth checked by Nginx), except paths the template marks as
//! public (n8n webhooks).

use super::{agents, ContainerMode};
use crate::site::SiteSpec;

/// Folder of the basic-auth files (root:www-data 0640).
pub const AUTH_DIR: &str = "/etc/nginx/nanopanel-auth";

pub fn auth_file(name: &str) -> String {
    format!("{AUTH_DIR}/{name}.htpasswd")
}

fn proxy(port: u16) -> String {
    format!(
        "        proxy_pass http://127.0.0.1:{port};\n        proxy_http_version 1.1;\n        proxy_set_header Host $host;\n        proxy_set_header X-Real-IP $remote_addr;\n        proxy_set_header X-Forwarded-For $remote_addr;\n        proxy_set_header X-Forwarded-Proto $scheme;\n        proxy_set_header X-Forwarded-Host $host;\n        proxy_set_header Upgrade $http_upgrade;\n        proxy_set_header Connection $np_connection_upgrade;\n        proxy_read_timeout 3600s;\n        proxy_send_timeout 3600s;\n"
    )
}

pub fn locations(spec: &SiteSpec, port: u16) -> String {
    let Some(c) = &spec.container else { return String::new() };
    match &c.mode {
        ContainerMode::Compose => format!("\n    location / {{\n{}    }}\n", proxy(port)),
        ContainerMode::Agent { template, .. } => {
            let mut out = String::new();
            for p in agents::public_paths(*template) {
                out += &format!("\n    # public: called by other services, protected by the app itself\n    location {p} {{\n        auth_basic off;\n{}    }}\n", proxy(port));
            }
            out += &format!(
                "\n    # dashboard: only with the login shown in the panel\n    location / {{\n        auth_basic \"{}\";\n        auth_basic_user_file {};\n        proxy_set_header Authorization \"\";\n{}    }}\n",
                template.label(),
                auth_file(&spec.name),
                proxy(port)
            );
            out
        }
    }
}
