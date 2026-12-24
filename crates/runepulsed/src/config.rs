use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};

use pulse_protocol::DEFAULT_PORT;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DaemonConfig {
    #[serde(default = "default_host_name")]
    pub host_name: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default)]
    pub bind_ips: Vec<IpAddr>,
    #[serde(default)]
    pub allow_unauthenticated: bool,
    #[serde(default = "default_allowed_roots")]
    pub allowed_roots: Vec<PathBuf>,
    #[serde(default)]
    pub watch_repos: Vec<PathBuf>,
    #[serde(default)]
    pub bearer_token: Option<String>,
    #[serde(default = "default_max_watched_repos")]
    pub max_watched_repos: usize,
    #[serde(default = "default_max_file_bytes")]
    pub max_file_bytes: u64,
    #[serde(default = "default_file_ttl_secs")]
    pub file_ttl_secs: u64,
    #[serde(default)]
    pub event_log_path: Option<PathBuf>,
}

fn default_port() -> u16 {
    DEFAULT_PORT
}

fn default_max_watched_repos() -> usize {
    16
}

fn default_max_file_bytes() -> u64 {
    2 * 1024 * 1024
}

fn default_file_ttl_secs() -> u64 {
    1800
}

fn default_host_name() -> String {
    if let Ok(name) = std::env::var("RUNEPULSE_HOST")
        && !name.trim().is_empty()
    {
        return name.trim().to_string();
    }
    if let Ok(raw) = std::fs::read_to_string("/etc/hostname") {
        let h = raw.trim();
        if !h.is_empty() {
            return h.to_string();
        }
    }
    if let Ok(out) = std::process::Command::new("hostname").arg("-s").output()
        && out.status.success()
    {
        let h = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !h.is_empty() {
            return h;
        }
    }
    "local".to_string()
}

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

fn default_allowed_roots() -> Vec<PathBuf> {
    let home = home_dir();
    let candidates = [
        home.join("Documents/Projects"),
        home.join("Projects"),
        home.join("projects"),
        home.join("code"),
        home.join("dev"),
        home.join("src"),
        home.join("repos"),
    ];
    candidates.into_iter().filter(|p| p.exists()).collect()
}

pub fn expand_tilde(path: &Path) -> PathBuf {
    if let Some(s) = path.to_str() {
        if let Some(rest) = s.strip_prefix("~/") {
            return home_dir().join(rest);
        }
        if s == "~" {
            return home_dir();
        }
    }
    path.to_path_buf()
}

pub fn is_forbidden_root(path: &Path) -> bool {
    let home = std::fs::canonicalize(home_dir()).unwrap_or_else(|_| home_dir());
    let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    const FORBIDDEN: &[&str] = &[
        "/",
        "/tmp",
        "/private/tmp",
        "/etc",
        "/var",
        "/usr",
        "/proc",
        "/sys",
        "/root",
    ];
    if FORBIDDEN.iter().any(|p| canon == Path::new(p)) || canon == home {
        return true;
    }
    if home.starts_with(&canon) {
        return true;
    }
    false
}

pub fn detect_tailscale_ipv4() -> Option<Ipv4Addr> {
    let out = std::process::Command::new("tailscale")
        .args(["ip", "-4"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        if let Ok(ip) = line.trim().parse::<Ipv4Addr>() {
            return Some(ip);
        }
    }
    None
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            host_name: default_host_name(),
            port: default_port(),
            bind_ips: Vec::new(),
            allow_unauthenticated: false,
            allowed_roots: default_allowed_roots(),
            watch_repos: Vec::new(),
            bearer_token: None,
            max_watched_repos: default_max_watched_repos(),
            max_file_bytes: default_max_file_bytes(),
            file_ttl_secs: default_file_ttl_secs(),
            event_log_path: None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct CliOverrides {
    pub config_path: Option<PathBuf>,
    pub host_name: Option<String>,
    pub port: Option<u16>,
    pub bind_ips: Vec<IpAddr>,
    pub bind_tailscale: bool,
    pub allow_unauthenticated: bool,
    pub extra_roots: Vec<PathBuf>,
    pub watch_repos: Vec<PathBuf>,
    pub event_log_path: Option<PathBuf>,
}

impl DaemonConfig {
    pub fn load() -> Self {
        Self::load_with_overrides(&CliOverrides::default())
    }

    pub fn load_with_overrides(cli: &CliOverrides) -> Self {
        let cfg_path = cli
            .config_path
            .clone()
            .unwrap_or_else(|| home_dir().join(".config/runepulse/daemon.toml"));
        let mut cfg = match std::fs::read_to_string(&cfg_path) {
            Ok(raw) => match toml::from_str::<DaemonConfig>(&raw) {
                Ok(parsed) => parsed,
                Err(e) => {
                    tracing::warn!(
                        path = %cfg_path.display(),
                        error = %e,
                        "failed to parse daemon.toml; using defaults"
                    );
                    DaemonConfig::default()
                }
            },
            Err(_) => DaemonConfig::default(),
        };

        if let Ok(tok) = std::env::var("RUNEPULSE_TOKEN")
            && !tok.trim().is_empty()
        {
            cfg.bearer_token = Some(tok.trim().to_string());
        }
        if let Ok(port_str) = std::env::var("RUNEPULSE_PORT")
            && let Ok(p) = port_str.parse::<u16>()
        {
            cfg.port = p;
        }
        if let Ok(log_str) = std::env::var("RUNEPULSE_EVENT_LOG")
            && !log_str.trim().is_empty()
        {
            cfg.event_log_path = Some(PathBuf::from(log_str.trim()));
        }
        if let Some(ref host) = cli.host_name {
            cfg.host_name = host.clone();
        }
        if let Some(ref log_p) = cli.event_log_path {
            cfg.event_log_path = Some(log_p.clone());
        }
        if let Some(port) = cli.port {
            cfg.port = port;
        }
        if cli.allow_unauthenticated {
            cfg.allow_unauthenticated = true;
        }
        if !cli.bind_ips.is_empty() {
            cfg.bind_ips.extend(cli.bind_ips.iter().copied());
        }
        if cli.bind_tailscale
            && let Some(ts) = detect_tailscale_ipv4()
        {
            cfg.bind_ips.push(IpAddr::V4(ts));
        }

        for r in &cli.extra_roots {
            cfg.allowed_roots.push(r.clone());
        }
        for w in &cli.watch_repos {
            cfg.watch_repos.push(w.clone());
            cfg.allowed_roots.push(w.clone());
        }

        cfg.allowed_roots = cfg
            .allowed_roots
            .into_iter()
            .map(|p| expand_tilde(&p))
            .filter_map(|p| {
                if is_forbidden_root(&p) {
                    tracing::warn!(path = %p.display(), "ignoring forbidden allowed_root");
                    return None;
                }
                std::fs::canonicalize(&p).ok()
            })
            .collect();
        cfg.allowed_roots.sort();
        cfg.allowed_roots.dedup();

        cfg.watch_repos = cfg
            .watch_repos
            .into_iter()
            .map(|p| expand_tilde(&p))
            .filter_map(|p| std::fs::canonicalize(&p).ok())
            .collect();
        cfg.watch_repos.sort();
        cfg.watch_repos.dedup();

        cfg.event_log_path = cfg.event_log_path.map(|p| expand_tilde(&p));

        cfg
    }

    pub fn bind_addrs(&self) -> Vec<SocketAddr> {
        let mut ips: Vec<IpAddr> = if self.bind_ips.is_empty() {
            vec![IpAddr::V4(Ipv4Addr::LOCALHOST)]
        } else {
            self.bind_ips
                .iter()
                .copied()
                .filter(|ip| {
                    if ip.is_unspecified() {
                        tracing::warn!(%ip, "refusing to bind unspecified address (0.0.0.0 / ::)");
                        return false;
                    }
                    if !ip.is_loopback() && self.bearer_token.is_none() && !self.allow_unauthenticated
                    {
                        tracing::warn!(
                            %ip,
                            "refusing non-loopback bind without bearer_token (set bearer_token or --allow-unauthenticated)"
                        );
                        return false;
                    }
                    true
                })
                .collect()
        };
        if ips.is_empty() {
            ips.push(IpAddr::V4(Ipv4Addr::LOCALHOST));
        }
        ips.sort_unstable();
        ips.dedup();
        ips.into_iter()
            .map(|ip| SocketAddr::new(ip, self.port))
            .collect()
    }

    pub fn hook_socket_path() -> PathBuf {
        if let Ok(sock) = std::env::var("RUNEPULSE_SOCK")
            && !sock.trim().is_empty()
        {
            return PathBuf::from(sock.trim());
        }
        if let Ok(dir) = std::env::var("XDG_RUNTIME_DIR")
            && !dir.is_empty()
        {
            return PathBuf::from(dir).join("runepulse.sock");
        }
        let user = std::env::var("USER").unwrap_or_else(|_| "user".to_string());
        let safe_user: String = user
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
            .collect();
        PathBuf::from(format!("/tmp/runepulse-{safe_user}.sock"))
    }
}
