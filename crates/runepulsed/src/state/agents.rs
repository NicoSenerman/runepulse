use std::collections::HashSet;
use std::path::Path;

use pulse_protocol::{AgentInfo, AgentStatus, StreamEvent};

use super::AppState;

pub fn default_agent_info(
    id: String,
    harness: String,
    label: String,
    status: AgentStatus,
    ts_ms: u64,
) -> AgentInfo {
    AgentInfo {
        id,
        terminal_id: None,
        pane_id: None,
        session_id: None,
        harness,
        label,
        workspace: None,
        repo_root: None,
        status,
        blocked_reason: None,
        active_tool: None,
        active_path: None,
        active_since_ms: None,
        last_exit_code: None,
        output_tail: None,
        subagents: Vec::new(),
        updated_at_ms: ts_ms,
        fg_pid: None,
        bash_error_streak: 0,
        mutated_folders: 0,
        drifted_repo: None,
    }
}

impl AppState {
    pub async fn agent_snapshot(&self, id: &str) -> Option<AgentInfo> {
        self.inner.read().await.agents.get(id).cloned()
    }

    pub async fn agent_repo_root(&self, id: &str) -> Option<String> {
        self.inner
            .read()
            .await
            .agents
            .get(id)
            .and_then(|a| a.repo_root.clone())
    }

    pub async fn resolve_agent_identity(
        &self,
        sock_stem: &str,
        client_fg_pid: Option<u32>,
        session_id: Option<&str>,
        harness: &str,
    ) -> (String, String) {
        let inner = self.inner.read().await;
        if let Some(pid) = client_fg_pid {
            for agent in inner.agents.values() {
                if agent.fg_pid == Some(pid) {
                    return (agent.id.clone(), agent.label.clone());
                }
            }
        }
        if let Some(sid) = session_id {
            for agent in inner.agents.values() {
                if agent.session_id.as_deref() == Some(sid) {
                    return (agent.id.clone(), agent.label.clone());
                }
            }
        }
        let fallback_id = format!("pitui:{sock_stem}");
        if let Some(existing) = inner.agents.get(&fallback_id) {
            return (existing.id.clone(), existing.label.clone());
        }
        let short_stem = sock_stem.strip_prefix("daemon-").unwrap_or(sock_stem);
        let prefix: String = short_stem.chars().take(8).collect();
        let label = format!("{harness}:{prefix}");
        (fallback_id, label)
    }

    /// Atomically inserts or merges an agent under a single write lock, broadcasting only when
    /// `mutate` returns `true` (or when newly inserted).
    pub async fn upsert_agent_with<F, D>(&self, id: &str, make_default: D, mutate: F)
    where
        D: FnOnce() -> AgentInfo,
        F: FnOnce(&mut AgentInfo, bool) -> bool,
    {
        let (broadcast_agent, maybe_repo) = {
            let mut inner = self.inner.write().await;
            let existed = inner.agents.contains_key(id);
            let entry = inner
                .agents
                .entry(id.to_string())
                .or_insert_with(make_default);
            let changed = mutate(entry, existed);
            if !existed || changed {
                (Some(entry.clone()), entry.repo_root.clone())
            } else {
                (None, None)
            }
        };

        if let Some(ref root) = maybe_repo {
            self.promote_repo_if_allowed(Path::new(root)).await;
        }
        if let Some(agent) = broadcast_agent {
            let seq = self.next_seq();
            self.emit(StreamEvent::AgentUpdate { seq, agent });
        }
    }

    /// Atomically mutates an existing agent under one write lock without overwriting unrelated fields.
    pub async fn mutate_agent_if_present<F>(&self, id: &str, mutate: F)
    where
        F: FnOnce(&mut AgentInfo) -> bool,
    {
        let broadcast_agent = {
            let mut inner = self.inner.write().await;
            if let Some(entry) = inner.agents.get_mut(id) {
                if mutate(entry) {
                    Some(entry.clone())
                } else {
                    None
                }
            } else {
                None
            }
        };

        if let Some(agent) = broadcast_agent {
            let seq = self.next_seq();
            self.emit(StreamEvent::AgentUpdate { seq, agent });
        }
    }

    pub async fn remove_agent(&self, id: &str) -> bool {
        let removed = self.inner.write().await.agents.remove(id).is_some();
        if removed {
            let seq = self.next_seq();
            self.emit(StreamEvent::AgentRemoved {
                seq,
                agent_id: id.to_string(),
            });
        }
        removed
    }

    pub async fn prune_agents_with_prefix(
        &self,
        prefix: &str,
        keep: &HashSet<String>,
    ) -> Vec<String> {
        let removed: Vec<String> = {
            let mut inner = self.inner.write().await;
            let stale: Vec<String> = inner
                .agents
                .keys()
                .filter(|k| k.starts_with(prefix) && !keep.contains(*k))
                .cloned()
                .collect();
            for id in &stale {
                inner.agents.remove(id);
            }
            stale
        };
        for id in &removed {
            let seq = self.next_seq();
            self.emit(StreamEvent::AgentRemoved {
                seq,
                agent_id: id.clone(),
            });
        }
        removed
    }
}
