use std::collections::{HashMap, HashSet};
use std::path::Path;

use pulse_protocol::{AgentInfo, AgentStatus, StreamEvent, SubagentInfo};

use super::AppState;

/// How long finished (`Done`/`Idle`) subagents remain visible before pruning.
pub(in crate::state) const SUBAGENT_DONE_TTL_MS: u64 = 150_000;

fn subagents_semantically_equal(a: &[SubagentInfo], b: &[SubagentInfo]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b.iter()).all(|(x, y)| {
        x.id == y.id
            && x.role == y.role
            && x.status == y.status
            && x.active_tool == y.active_tool
            && x.active_path == y.active_path
    })
}

fn agents_semantically_equal(a: &AgentInfo, b: &AgentInfo) -> bool {
    a.terminal_id == b.terminal_id
        && a.pane_id == b.pane_id
        && a.session_id == b.session_id
        && a.harness == b.harness
        && a.label == b.label
        && a.workspace == b.workspace
        && a.repo_root == b.repo_root
        && a.status == b.status
        && a.blocked_reason == b.blocked_reason
        && a.active_tool == b.active_tool
        && a.active_path == b.active_path
        && a.active_since_ms == b.active_since_ms
        && a.last_exit_code == b.last_exit_code
        && a.output_tail == b.output_tail
        && a.fg_pid == b.fg_pid
        && a.bash_error_streak == b.bash_error_streak
        && a.mutated_folders == b.mutated_folders
        && a.drifted_repo == b.drifted_repo
        && subagents_semantically_equal(&a.subagents, &b.subagents)
}

/// Prepares an `AgentInfo` for SSE broadcast:
/// - If `output_tail` did not change from `prev` (and is `Some`), omit it (`None`) on the wire
///   so UI clients keep their cached tail without re-receiving kilobytes on every status/tool tick.
/// - If `output_tail` was explicitly cleared (`Some -> None`), send `Some("")` so UI clears cache.
fn prepare_wire_agent(prev: Option<&AgentInfo>, cur: &AgentInfo) -> AgentInfo {
    let mut wire = cur.clone();
    if let Some(p) = prev {
        if cur.output_tail.is_some() && cur.output_tail == p.output_tail {
            wire.output_tail = None;
        } else if cur.output_tail.is_none() && p.output_tail.is_some() {
            wire.output_tail = Some(String::new());
        }
    }
    wire
}

/// Merges an incoming subagent snapshot against `existing`, preserving per-subagent `updated_at_ms`
/// whenever semantic fields are unchanged, dropping expired `Done`/`Idle` subagents, and sorting
/// deterministically by `id`.
pub fn merge_subagents_with_ttl(
    existing: &[SubagentInfo],
    incoming: Vec<SubagentInfo>,
    now_ms: u64,
) -> Vec<SubagentInfo> {
    let prev_by_id: HashMap<&str, &SubagentInfo> =
        existing.iter().map(|s| (s.id.as_str(), s)).collect();
    let mut merged: Vec<SubagentInfo> = Vec::with_capacity(incoming.len());
    for mut sub in incoming {
        if let Some(prev) = prev_by_id.get(sub.id.as_str())
            && prev.role == sub.role
            && prev.status == sub.status
            && prev.active_tool == sub.active_tool
            && prev.active_path == sub.active_path
        {
            sub.updated_at_ms = prev.updated_at_ms;
        }
        let finished = matches!(sub.status, AgentStatus::Done | AgentStatus::Idle);
        if finished && now_ms.saturating_sub(sub.updated_at_ms) > SUBAGENT_DONE_TTL_MS {
            continue;
        }
        merged.push(sub);
    }
    merged.sort_by(|a, b| a.id.cmp(&b.id));
    merged
}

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
    /// newly inserted or semantically changed (ignoring timestamp-only churn) and delta-omitting
    /// unchanged `output_tail` on the SSE wire.
    pub async fn upsert_agent_with<F, D>(&self, id: &str, make_default: D, mutate: F)
    where
        D: FnOnce() -> AgentInfo,
        F: FnOnce(&mut AgentInfo, bool) -> bool,
    {
        let (broadcast_agent, maybe_repo) = {
            let mut inner = self.inner.write().await;
            let prev = inner.agents.get(id).cloned();
            let existed = prev.is_some();
            let entry = inner
                .agents
                .entry(id.to_string())
                .or_insert_with(make_default);
            let requested = mutate(entry, existed);
            let semantically_changed = match prev.as_ref() {
                None => true,
                Some(p) => requested && !agents_semantically_equal(p, entry),
            };
            if semantically_changed {
                let wire = prepare_wire_agent(prev.as_ref(), entry);
                (Some(wire), entry.repo_root.clone())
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

    /// Atomically mutates an existing agent under one write lock, broadcasting only on semantic
    /// changes and delta-omitting unchanged `output_tail` on the wire.
    pub async fn mutate_agent_if_present<F>(&self, id: &str, mutate: F)
    where
        F: FnOnce(&mut AgentInfo) -> bool,
    {
        let broadcast_agent = {
            let mut inner = self.inner.write().await;
            if let Some(entry) = inner.agents.get_mut(id) {
                let prev = entry.clone();
                if mutate(entry) && !agents_semantically_equal(&prev, entry) {
                    Some(prepare_wire_agent(Some(&prev), entry))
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
