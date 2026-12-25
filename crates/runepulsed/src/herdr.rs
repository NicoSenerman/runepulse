use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use pulse_protocol::{AgentStatus, FocusRequest, FocusResponse};
use serde_json::Value;
use tokio::process::Command;

use crate::state::{AppState, default_agent_info, now_ms};

fn herdr_core_bin() -> String {
    if let Ok(p) = std::env::var("HERDR_CORE_BIN")
        && !p.is_empty()
    {
        return p;
    }
    let local = crate::config::home_dir().join(".local/bin/herdr-core");
    if local.exists() {
        return local.to_string_lossy().into_owned();
    }
    "herdr-core".to_string()
}

pub fn parse_status(s: Option<&str>) -> AgentStatus {
    match s.unwrap_or("") {
        "working" | "running" | "active" => AgentStatus::Working,
        "blocked" | "waiting" | "attention" => AgentStatus::Blocked,
        "done" | "completed" => AgentStatus::Done,
        "idle" => AgentStatus::Idle,
        _ => AgentStatus::Unknown,
    }
}

#[derive(Debug, PartialEq, Eq)]
struct LiveTerminal {
    addr: String,
    status: AgentStatus,
    where_str: Option<String>,
    agent_name: String,
}

fn parse_ls_terminals(val: &Value, local_host: &str) -> Vec<LiveTerminal> {
    let Some(terms) = val.get("terminals").and_then(Value::as_array) else {
        return Vec::new();
    };
    terms
        .iter()
        .filter_map(|t| {
            let addr = t.get("address").and_then(Value::as_str)?;
            if t.get("state").and_then(Value::as_str).unwrap_or("") != "live" {
                return None;
            }
            // Skip federated remote terminals belonging to another host (e.g. `devbox/t10`
            // queried via a local herdr-core) so each host daemon only reports its own agents.
            if let Some((prefix, _)) = addr.split_once('/')
                && !prefix.eq_ignore_ascii_case(local_host)
            {
                return None;
            }
            Some(LiveTerminal {
                addr: addr.to_string(),
                status: parse_status(t.get("status").and_then(Value::as_str)),
                where_str: t.get("where").and_then(Value::as_str).map(String::from),
                agent_name: t
                    .get("agent")
                    .and_then(Value::as_str)
                    .unwrap_or("shell")
                    .to_string(),
            })
        })
        .collect()
}

#[derive(Debug, Default, PartialEq, Eq)]
struct ParsedHcDetail {
    fg_pid: Option<u32>,
    harness: Option<String>,
    raw_repo: Option<String>,
    label: Option<String>,
    session_id: Option<String>,
}

fn parse_hc_detail(
    detail: &Value,
    addr: &str,
    where_str: Option<&str>,
    current_label: &str,
) -> ParsedHcDetail {
    let mut out = ParsedHcDetail::default();
    if let Some(pid) = detail
        .get("foreground")
        .and_then(|f| f.get("pid"))
        .or_else(|| detail.get("pid"))
        .and_then(Value::as_u64)
    {
        out.fg_pid = Some(pid as u32);
    }
    if let Some(labels) = detail.get("labels").and_then(Value::as_object) {
        if let Some(h) = labels.get("herdr.harness").and_then(Value::as_str) {
            out.harness = Some(h.to_string());
        }
        if let Some(r) = labels.get("herdr.repo").and_then(Value::as_str) {
            out.raw_repo = Some(r.to_string());
        }
        if let Some(proj) = labels.get("herdr.project").and_then(Value::as_str) {
            out.label = Some(if let Some(w) = where_str {
                format!("{proj} ({w})")
            } else {
                proj.to_string()
            });
        }
    }
    if let Some(argv) = detail
        .get("foreground")
        .and_then(|f| f.get("argv"))
        .and_then(Value::as_array)
    {
        let args: Vec<&str> = argv.iter().filter_map(Value::as_str).collect();
        if let Some(pos) = args.iter().position(|a| *a == "--harness")
            && let Some(h) = args.get(pos + 1)
        {
            out.harness = Some((*h).to_string());
        }
        if let Some(pos) = args.iter().position(|a| *a == "--resume")
            && let Some(res) = args.get(pos + 1)
        {
            out.session_id = Some((*res).to_string());
        }
    }
    if out.label.is_none()
        && current_label == addr
        && let Some(title) = detail.get("title").and_then(Value::as_str)
        && !title.is_empty()
    {
        out.label = Some(title.to_string());
    }
    out
}

const DETAIL_RETRY_SECS: u64 = 30;

pub fn spawn_herdr_poller(state: Arc<AppState>) {
    tokio::spawn(async move {
        let bin = herdr_core_bin();
        let mut probed_details: HashMap<String, Instant> = HashMap::new();
        loop {
            match poll_herdr_core_once(&bin, &state, &mut probed_details).await {
                Ok(connected) => state.set_herdr_connected(connected).await,
                Err(e) => {
                    tracing::debug!(error = %e, "herdr-core poll error");
                    state.set_herdr_connected(false).await;
                }
            }
            let sleep_secs = if state.has_subscribers() { 3 } else { 8 };
            tokio::time::sleep(Duration::from_secs(sleep_secs)).await;
        }
    });
}

async fn poll_herdr_core_once(
    bin: &str,
    state: &Arc<AppState>,
    probed_details: &mut HashMap<String, Instant>,
) -> Result<bool, String> {
    let mut cmd = Command::new(bin);
    cmd.args(["ls", "--json"]).kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(4), cmd.output())
        .await
        .map_err(|_| "hc ls timeout".to_string())?
        .map_err(|e| e.to_string())?;

    if !out.status.success() {
        return Ok(false);
    }
    let val: Value = serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;
    let terms = parse_ls_terminals(&val, &state.config.host_name);

    let mut seen_ids = HashSet::new();
    let ts = now_ms();

    for t in terms {
        let agent_id = format!("hc:{}", t.addr);
        seen_ids.insert(agent_id.clone());

        let prev = state.agent_snapshot(&agent_id).await;
        let now_inst = Instant::now();
        let last_probe = probed_details.get(&agent_id).copied();
        let status_changed = prev.as_ref().is_some_and(|e| e.status != t.status);
        let pid_retry_due = prev.as_ref().is_some_and(|e| e.fg_pid.is_none())
            && last_probe.is_none_or(|at| {
                now_inst.duration_since(at) >= Duration::from_secs(DETAIL_RETRY_SECS)
            });
        let needs_detail = last_probe.is_none() || status_changed || pid_retry_due;

        let mut harness = prev
            .as_ref()
            .map(|e| e.harness.clone())
            .unwrap_or(t.agent_name);
        let mut label = prev
            .as_ref()
            .map(|e| e.label.clone())
            .or_else(|| t.where_str.clone())
            .unwrap_or_else(|| t.addr.clone());
        let mut repo_root: Option<String> = None;
        let mut session_id = prev.as_ref().and_then(|e| e.session_id.clone());
        let mut fg_pid = prev.as_ref().and_then(|e| e.fg_pid);

        if needs_detail {
            probed_details.insert(agent_id.clone(), now_inst);
            if let Some(detail) = fetch_hc_detail(bin, &t.addr).await {
                let parsed = parse_hc_detail(&detail, &t.addr, t.where_str.as_deref(), &label);
                if let Some(pid) = parsed.fg_pid {
                    fg_pid = Some(pid);
                }
                if let Some(h) = parsed.harness {
                    harness = h;
                }
                if let Some(r) = parsed.raw_repo
                    && let Some(promoted) = state.promote_repo_if_allowed(Path::new(&r)).await
                {
                    repo_root = Some(promoted);
                }
                if let Some(l) = parsed.label {
                    label = l;
                }
                if let Some(s) = parsed.session_id {
                    session_id = Some(s);
                }
            }
        }

        // Merge ONLY herdr-owned fields inside one write lock
        let addr_c = t.addr.clone();
        let where_c = t.where_str.clone();
        let status = t.status;
        state
            .upsert_agent_with(
                &agent_id,
                || {
                    let mut info = default_agent_info(
                        agent_id.clone(),
                        harness.clone(),
                        label.clone(),
                        status,
                        ts,
                    );
                    info.terminal_id = Some(addr_c.clone());
                    info.session_id = session_id.clone();
                    info.workspace = where_c.clone();
                    info.repo_root = repo_root.clone();
                    info.fg_pid = fg_pid;
                    info
                },
                |info, existed| {
                    let eff_status =
                        if info.status == AgentStatus::Blocked && status == AgentStatus::Working {
                            AgentStatus::Blocked
                        } else if info.status == AgentStatus::Done && status == AgentStatus::Idle {
                            AgentStatus::Done
                        } else {
                            status
                        };
                    let new_repo = repo_root.clone().or_else(|| info.repo_root.clone());
                    let changed = !existed
                        || info.status != eff_status
                        || info.harness != harness
                        || info.label != label
                        || info.repo_root != new_repo
                        || info.session_id != session_id
                        || info.workspace != where_c
                        || info.fg_pid != fg_pid;

                    info.harness = harness.clone();
                    info.label = label.clone();
                    info.workspace = where_c.clone();
                    info.repo_root = new_repo;
                    info.session_id = session_id.clone();
                    info.fg_pid = fg_pid;
                    info.status = eff_status;
                    if info.status != AgentStatus::Blocked {
                        info.blocked_reason = None;
                    }
                    if matches!(info.status, AgentStatus::Done | AgentStatus::Idle) {
                        info.active_tool = None;
                        info.active_path = None;
                        info.active_since_ms = None;
                    }
                    if changed {
                        info.updated_at_ms = ts;
                    }
                    changed
                },
            )
            .await;
    }

    let pruned = state.prune_agents_with_prefix("hc:", &seen_ids).await;
    for id in pruned {
        probed_details.remove(&id);
    }

    Ok(true)
}

async fn fetch_hc_detail(bin: &str, addr: &str) -> Option<Value> {
    let mut cmd = Command::new(bin);
    cmd.args(["get", addr, "--json"]).kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(2), cmd.output())
        .await
        .ok()?
        .ok()?;
    if !out.status.success() {
        return None;
    }
    serde_json::from_slice(&out.stdout).ok()
}

fn is_safe_focus_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && !id.starts_with('-')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':' | b'/'))
}

pub async fn focus_terminal(req: FocusRequest) -> FocusResponse {
    if let Some(tid) = req.terminal_id {
        if !is_safe_focus_id(&tid) {
            return FocusResponse {
                ok: false,
                message: Some("invalid terminal_id".to_string()),
            };
        }
        let bin = herdr_core_bin();
        let mut cmd = Command::new(&bin);
        cmd.args(["focus", "--", &tid]).kill_on_drop(true);
        let res = tokio::time::timeout(Duration::from_secs(3), cmd.output()).await;
        match res {
            Ok(Ok(o)) if o.status.success() => {
                return FocusResponse {
                    ok: true,
                    message: Some(format!("focused {tid}")),
                };
            }
            Ok(Ok(o)) => {
                let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
                return FocusResponse {
                    ok: false,
                    message: Some(if err.is_empty() {
                        format!("herdr-core focus failed for {tid}")
                    } else {
                        err
                    }),
                };
            }
            _ => {
                return FocusResponse {
                    ok: false,
                    message: Some(format!("failed invoking {bin} focus {tid}")),
                };
            }
        }
    }
    if let Some(pid) = req.pane_id {
        if !is_safe_focus_id(&pid) {
            return FocusResponse {
                ok: false,
                message: Some("invalid pane_id".to_string()),
            };
        }
        let mut cmd = Command::new("herdr");
        cmd.args(["pane", "focus", "--", &pid]).kill_on_drop(true);
        let res = tokio::time::timeout(Duration::from_secs(3), cmd.output()).await;
        if let Ok(Ok(o)) = res {
            return FocusResponse {
                ok: o.status.success(),
                message: Some(String::from_utf8_lossy(&o.stderr).trim().to_string()),
            };
        }
    }
    FocusResponse {
        ok: false,
        message: Some("no terminal_id or pane_id provided".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ls_terminals_and_hc_detail() {
        let ls: Value = serde_json::from_str(
            r#"{"terminals":[
                {"address":"t1","state":"live","status":"working","where":"main / 1","agent":"pi"},
                {"address":"devbox/t9","state":"live","status":"working","where":"api / 1","agent":"pi"},
                {"address":"t2","state":"dead","status":"idle"}
            ]}"#,
        )
        .unwrap();
        let terms = parse_ls_terminals(&ls, "laptop");
        assert_eq!(terms.len(), 1);
        assert_eq!(terms[0].addr, "t1");
        assert_eq!(terms[0].status, AgentStatus::Working);

        let detail: Value = serde_json::from_str(
            r#"{"foreground":{"pid":4242,"argv":["pi","--harness","claude","--resume","s-9"]},"labels":{"herdr.project":"runepulse","herdr.repo":"/repo"}}"#,
        )
        .unwrap();
        let parsed = parse_hc_detail(&detail, "t1", Some("main / 1"), "t1");
        assert_eq!(parsed.fg_pid, Some(4242));
        assert_eq!(parsed.harness.as_deref(), Some("claude"));
        assert_eq!(parsed.session_id.as_deref(), Some("s-9"));
        assert_eq!(parsed.label.as_deref(), Some("runepulse (main / 1)"));
        assert_eq!(parsed.raw_repo.as_deref(), Some("/repo"));
    }
}
