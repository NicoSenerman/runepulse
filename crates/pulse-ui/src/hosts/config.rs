use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HostConfig {
    pub id: String,
    pub label: String,
    pub url: String,
    #[serde(default)]
    pub zed_ssh: Option<String>,
    #[serde(default)]
    pub bearer_token: Option<String>,
    #[serde(default)]
    pub bearer_token_env: Option<String>,
}

impl HostConfig {
    pub fn resolved_bearer_token(&self) -> Option<String> {
        if let Some(ref env_key) = self.bearer_token_env
            && let Ok(val) = std::env::var(env_key)
            && !val.trim().is_empty()
        {
            return Some(val.trim().to_string());
        }
        self.bearer_token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HostsFile {
    #[serde(default = "default_host_id")]
    pub default_host: String,
    #[serde(default)]
    pub hosts: Vec<HostConfig>,
}

fn default_host_id() -> String {
    "local".to_string()
}

impl Default for HostsFile {
    fn default() -> Self {
        Self {
            default_host: "local".to_string(),
            hosts: vec![HostConfig {
                id: "local".to_string(),
                label: "local".to_string(),
                url: "http://127.0.0.1:7742".to_string(),
                zed_ssh: None,
                bearer_token: None,
                bearer_token_env: Some("RUNEPULSE_TOKEN".to_string()),
            }],
        }
    }
}

pub fn load_hosts_config() -> HostsFile {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"));
    let path = home.join(".config/runepulse/hosts.toml");
    if let Ok(raw) = std::fs::read_to_string(&path)
        && let Ok(mut parsed) = toml::from_str::<HostsFile>(&raw)
        && !parsed.hosts.is_empty()
    {
        for h in &mut parsed.hosts {
            h.bearer_token = h.resolved_bearer_token();
        }
        return parsed;
    }
    let mut def = HostsFile::default();
    for h in &mut def.hosts {
        h.bearer_token = h.resolved_bearer_token();
    }
    def
}
