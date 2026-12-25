mod procfs;
pub mod protocol;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use pulse_protocol::{AgentStatus, PulseAction};
use serde_json::Value;
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::Mutex;

use crate::config::home_dir;
use crate::noise::is_hard_noise_path;
use crate::security::{CappedLine, MAX_SOCKET_LINE_BYTES, read_line_or_overflow_prefix};
use crate::state::{
    AppState, FilePulseInput, default_agent_info, merge_subagents_with_ttl, now_ms,
};

use self::procfs::resolve_socket_client_pid;
use self::protocol::{
    EnvelopeAction, classify_tool, extract_subagents_snapshot, extract_tool_result_tail,
    is_blocking_ui_request, short_path, unwrap_envelope,
};

fn pitui_runtime_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR").map(|d| PathBuf::from(d).join("pitui"))
}

pub fn spawn_pitui_tap(state: Arc<AppState>) {
    let active: Arc<Mutex<HashSet<PathBuf>>> = Arc::new(Mutex::new(HashSet::new()));
    tokio::spawn(async move {
        let mut last_reported_count: usize = usize::MAX;
        loop {
            if let Some(dir) = pitui_runtime_dir()
                && let Ok(rd) = std::fs::read_dir(&dir)
            {
                for entry in rd.flatten() {
                    let path = entry.path();
                    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                        continue;
                    };
                    if !name.starts_with("daemon-") || !name.ends_with(".sock") {
                        continue;
                    }
                    let mut guard = active.lock().await;
                    if guard.insert(path.clone()) {
                        let state_c = Arc::clone(&state);
                        let active_c = Arc::clone(&active);
                        tokio::spawn(async move {
                            run_single_tap(path.clone(), state_c.clone()).await;
                            let count = {
                                let mut g = active_c.lock().await;
                                g.remove(&path);
                                g.len()
                            };
                            state_c.set_pitui_sockets(count).await;
                        });
                    }
                }
                let count = active.lock().await.len();
                if count != last_reported_count {
                    last_reported_count = count;
                    state.set_pitui_sockets(count).await;
                }
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    });
}

const MAX_PENDING_TOOLS: usize = 32;
const PENDING_TOOL_TTL: Duration = Duration::from_secs(300);

struct PendingTool {
    tool_name: String,
    action: PulseAction,
    path: Option<String>,
    started_at: Instant,
}

struct StatusPatch<'a> {
    agent_id: &'a str,
    label: &'a str,
    harness: &'a str,
    status: AgentStatus,
    blocked_reason: Option<String>,
    active_tool: Option<String>,
    active_path: Option<String>,
    clear_active_tool: bool,
    clear_output_tail: bool,
    clear_exit_code: bool,
    ts: u64,
}

fn extract_json_str_field(raw: &str, key: &str) -> Option<String> {
    let key_pat = format!("\"{key}\"");
    let pos = raw.find(&key_pat)?;
    let rest = raw[pos + key_pat.len()..].trim_start();
    let rest = rest.strip_prefix(':')?.trim_start();
    let rest = rest.strip_prefix('"')?;
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

async fn run_single_tap(sock_path: PathBuf, state: Arc<AppState>) {
    let Ok(stream) = UnixStream::connect(&sock_path).await else {
        return;
    };
    let sock_stem = sock_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("pitui")
        .to_string();

    let (rd, mut wr) = stream.into_split();
    if wr
        .write_all(b"{\"_pitui_daemon\":\"hello\",\"replay_from\":null}\n")
        .await
        .is_err()
    {
        return;
    }
    let _ = wr.flush().await;

    let mut reader = BufReader::new(rd);
    let mut line_buf = Vec::with_capacity(2048);
    let mut harness = "agent".to_string();
    let mut session_id: Option<String> = None;
    let sock_c = sock_path.clone();
    let mut client_fg_pid: Option<u32> =
        tokio::task::spawn_blocking(move || resolve_socket_client_pid(&sock_c))
            .await
            .ok()
            .flatten();
    let mut last_pid_probe = Instant::now();
    let mut cached_identity: Option<(String, String, Instant)> = None;
    let mut pending_tools: HashMap<String, PendingTool> = HashMap::new();
    let mut fallback_call_seq: u64 = 0;
    let home = home_dir();

    while let Ok(Some(capped)) =
        read_line_or_overflow_prefix(&mut reader, &mut line_buf, MAX_SOCKET_LINE_BYTES, 4096).await
    {
        let line = match capped {
            CappedLine::Complete(s) => s,
            CappedLine::OverflowPrefix(prefix) => {
                // Rescue oversized `tool_execution_end` frames (>256 KB) so `pending_tools` never leaks!
                if prefix.contains("\"tool_execution_end\"") {
                    let call_id = extract_json_str_field(&prefix, "toolCallId");
                    let removed = call_id
                        .as_deref()
                        .and_then(|cid| pending_tools.remove(cid))
                        .or_else(|| {
                            pending_tools
                                .keys()
                                .next()
                                .cloned()
                                .and_then(|k| pending_tools.remove(&k))
                        });
                    let (aid, _) = if let Some((ref cid, ref clbl, _)) = cached_identity {
                        (cid.clone(), clbl.clone())
                    } else {
                        state
                            .resolve_agent_identity(
                                &sock_stem,
                                client_fg_pid,
                                session_id.as_deref(),
                                &harness,
                            )
                            .await
                    };
                    if let Some(p_tool) = removed {
                        if matches!(p_tool.action, PulseAction::BashOk | PulseAction::BashError) {
                            if let Some(repo_root) = state.agent_repo_root(&aid).await {
                                state.trigger_git_refresh_root(PathBuf::from(repo_root));
                            }
                        } else if let Some(ref p) = p_tool.path
                            && p_tool.action.is_mutation()
                        {
                            state.refresh_file_metrics(p).await;
                        }
                    }
                    let next_tool = pending_tools.values().next().map(|p| p.tool_name.clone());
                    let next_path = pending_tools.values().next().and_then(|p| p.path.clone());
                    let ts = now_ms();
                    state
                        .mutate_agent_if_present(&aid, |info| {
                            info.active_tool = next_tool.clone();
                            info.active_path = next_path.clone();
                            if info.active_tool.is_none() {
                                info.active_since_ms = None;
                            }
                            info.updated_at_ms = ts;
                            true
                        })
                        .await;
                }
                continue;
            }
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let payload = match unwrap_envelope(v) {
            EnvelopeAction::Harness(id) => {
                harness = id;
                continue;
            }
            EnvelopeAction::Frame(p) => p,
            EnvelopeAction::Ignore => continue,
        };
        let Some(frame_type) = payload.get("type").and_then(Value::as_str) else {
            continue;
        };
        if frame_type == "session" {
            if let Some(sid) = payload.get("id").and_then(Value::as_str) {
                session_id = Some(sid.to_string());
                cached_identity = None;
            }
            continue;
        }

        if client_fg_pid.is_none() && last_pid_probe.elapsed() >= Duration::from_secs(10) {
            last_pid_probe = Instant::now();
            let sock_c = sock_path.clone();
            client_fg_pid = tokio::task::spawn_blocking(move || resolve_socket_client_pid(&sock_c))
                .await
                .ok()
                .flatten();
            if client_fg_pid.is_some() {
                cached_identity = None;
            }
        }
        let (agent_id, agent_label) = if let Some((ref cid, ref clbl, at)) = cached_identity
            && at.elapsed() < Duration::from_secs(15)
        {
            (cid.clone(), clbl.clone())
        } else {
            let resolved = state
                .resolve_agent_identity(&sock_stem, client_fg_pid, session_id.as_deref(), &harness)
                .await;
            cached_identity = Some((resolved.0.clone(), resolved.1.clone(), Instant::now()));
            resolved
        };

        let ts = now_ms();
        match frame_type {
            "agent_start" | "turn_start" => {
                pending_tools.clear();
                apply_status(
                    &state,
                    StatusPatch {
                        agent_id: &agent_id,
                        label: &agent_label,
                        harness: &harness,
                        status: AgentStatus::Working,
                        blocked_reason: None,
                        active_tool: None,
                        active_path: None,
                        clear_active_tool: true,
                        clear_output_tail: true,
                        clear_exit_code: false,
                        ts,
                    },
                )
                .await;
            }
            "agent_end" | "agent_settled" => {
                pending_tools.clear();
                apply_status(
                    &state,
                    StatusPatch {
                        agent_id: &agent_id,
                        label: &agent_label,
                        harness: &harness,
                        status: AgentStatus::Done,
                        blocked_reason: None,
                        active_tool: None,
                        active_path: None,
                        clear_active_tool: true,
                        clear_output_tail: false,
                        clear_exit_code: true,
                        ts,
                    },
                )
                .await;
            }
            "ui_response" | "extension_ui_response" => {
                apply_status(
                    &state,
                    StatusPatch {
                        agent_id: &agent_id,
                        label: &agent_label,
                        harness: &harness,
                        status: AgentStatus::Working,
                        blocked_reason: None,
                        active_tool: None,
                        active_path: None,
                        clear_active_tool: false,
                        clear_output_tail: false,
                        clear_exit_code: false,
                        ts,
                    },
                )
                .await;
            }
            "ui_request" | "extension_ui_request" if is_blocking_ui_request(&payload) => {
                let reason = payload
                    .get("title")
                    .or_else(|| payload.get("message"))
                    .or_else(|| payload.get("method"))
                    .and_then(Value::as_str)
                    .unwrap_or("needs input")
                    .to_string();
                apply_status(
                    &state,
                    StatusPatch {
                        agent_id: &agent_id,
                        label: &agent_label,
                        harness: &harness,
                        status: AgentStatus::Blocked,
                        blocked_reason: Some(reason),
                        active_tool: None,
                        active_path: None,
                        clear_active_tool: false,
                        clear_output_tail: false,
                        clear_exit_code: false,
                        ts,
                    },
                )
                .await;
            }
            "tool_execution_start" => {
                let call_id = payload
                    .get("toolCallId")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .unwrap_or_else(|| {
                        fallback_call_seq += 1;
                        format!("anon-{fallback_call_seq}")
                    });
                let tool_name = payload
                    .get("toolName")
                    .or_else(|| payload.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or("tool")
                    .to_string();
                let args = payload.get("args").or_else(|| payload.get("input"));
                let base_dir = state.agent_repo_root(&agent_id).await;
                let (mut action, path, line_start, line_end) =
                    classify_tool(&tool_name, args, false, base_dir.as_deref(), &home, |p| {
                        Path::new(p).exists()
                    });
                let clean_path = path.and_then(|p| {
                    let pp = Path::new(&p);
                    if pp.is_dir() || is_hard_noise_path(pp) {
                        return None;
                    }
                    state
                        .jail
                        .validate(&p, true)
                        .ok()
                        .map(|v| v.to_string_lossy().into_owned())
                });
                let tool_lower = tool_name.to_ascii_lowercase();
                if (tool_lower.contains("write") || tool_lower.contains("create"))
                    && action == PulseAction::Edit
                    && let Some(ref p) = clean_path
                {
                    action = state.classify_write_action(p).await;
                }
                let now_inst = Instant::now();
                pending_tools
                    .retain(|_, p| now_inst.duration_since(p.started_at) < PENDING_TOOL_TTL);
                if pending_tools.len() >= MAX_PENDING_TOOLS
                    && let Some(oldest_k) = pending_tools
                        .iter()
                        .min_by_key(|(_, p)| p.started_at)
                        .map(|(k, _)| k.clone())
                {
                    pending_tools.remove(&oldest_k);
                }
                pending_tools.insert(
                    call_id,
                    PendingTool {
                        tool_name: tool_name.clone(),
                        action,
                        path: clean_path.clone(),
                        started_at: now_inst,
                    },
                );
                apply_status(
                    &state,
                    StatusPatch {
                        agent_id: &agent_id,
                        label: &agent_label,
                        harness: &harness,
                        status: AgentStatus::Working,
                        blocked_reason: None,
                        active_tool: Some(tool_name.clone()),
                        active_path: clean_path.clone(),
                        clear_active_tool: false,
                        clear_output_tail: false,
                        clear_exit_code: false,
                        ts,
                    },
                )
                .await;
                if let Some(ref p) = clean_path {
                    state
                        .record_file_pulse(FilePulseInput {
                            raw_path: p,
                            action,
                            agent_id: Some(agent_id.clone()),
                            agent_label: Some(agent_label.clone()),
                            subagent_id: None,
                            line_start,
                            line_end,
                            summary: format!("{tool_name} {}", short_path(p)),
                            from_hook: true,
                        })
                        .await;
                }
            }
            "tool_execution_end" => {
                handle_tool_end(
                    &state,
                    &payload,
                    &agent_id,
                    &agent_label,
                    &mut pending_tools,
                    ts,
                )
                .await;
            }
            "custom" | "entry_appended" | "agent_event" => {
                if let Some(subs) = extract_subagents_snapshot(&payload, ts) {
                    state
                        .mutate_agent_if_present(&agent_id, |info| {
                            info.subagents = merge_subagents_with_ttl(&info.subagents, subs, ts);
                            info.updated_at_ms = ts;
                            true
                        })
                        .await;
                }
            }
            _ => {}
        }
    }

    state.remove_agent(&format!("pitui:{sock_stem}")).await;
}

async fn handle_tool_end(
    state: &Arc<AppState>,
    payload: &Value,
    agent_id: &str,
    agent_label: &str,
    pending_tools: &mut HashMap<String, PendingTool>,
    ts: u64,
) {
    let call_id = payload
        .get("toolCallId")
        .and_then(Value::as_str)
        .unwrap_or("");
    let is_error = payload
        .get("isError")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let pending = if !call_id.is_empty() {
        pending_tools.remove(call_id)
    } else {
        pending_tools
            .keys()
            .next()
            .cloned()
            .and_then(|k| pending_tools.remove(&k))
    };
    let tool_name = payload
        .get("toolName")
        .and_then(Value::as_str)
        .map(String::from)
        .or_else(|| pending.as_ref().map(|p| p.tool_name.clone()))
        .unwrap_or_else(|| "tool".to_string());

    let (exit_code, output_tail) = extract_tool_result_tail(payload, is_error);
    let mut bash_code: Option<i32> = None;

    if let Some(p_tool) = pending {
        let final_action =
            if is_error && matches!(p_tool.action, PulseAction::BashOk | PulseAction::BashError) {
                PulseAction::BashError
            } else {
                p_tool.action
            };
        if matches!(final_action, PulseAction::BashError | PulseAction::BashOk) {
            let code = exit_code.or(if is_error { Some(1) } else { Some(0) });
            bash_code = code;
            state
                .record_non_file_event(
                    final_action,
                    Some(agent_id.to_string()),
                    Some(agent_label.to_string()),
                    None,
                    code,
                    format!("{tool_name} (exit {})", code.unwrap_or(0)),
                )
                .await;
            // Shell commands can run git commit/checkout/merge or edit files silently; reconcile repo state
            if let Some(repo_root) = state.agent_repo_root(agent_id).await {
                state.trigger_git_refresh_root(PathBuf::from(repo_root));
            }
        } else if let Some(ref p) = p_tool.path
            && final_action.is_mutation()
        {
            state.refresh_file_metrics(p).await;
        }
    }

    let next_tool = pending_tools.values().next().map(|p| p.tool_name.clone());
    let next_path = pending_tools.values().next().and_then(|p| p.path.clone());
    state
        .mutate_agent_if_present(agent_id, |info| {
            if let Some(code) = bash_code {
                info.last_exit_code = Some(code);
                if code == 0 {
                    info.bash_error_streak = 0;
                } else {
                    info.bash_error_streak = info.bash_error_streak.saturating_add(1);
                }
                if output_tail.is_some() {
                    info.output_tail = output_tail.clone();
                }
            }
            info.active_tool = next_tool.clone();
            info.active_path = next_path.clone();
            if info.active_tool.is_none() {
                info.active_since_ms = None;
            }
            info.updated_at_ms = ts;
            true
        })
        .await;
}

async fn apply_status(state: &Arc<AppState>, p: StatusPatch<'_>) {
    state
        .upsert_agent_with(
            p.agent_id,
            || {
                let mut info = default_agent_info(
                    p.agent_id.to_string(),
                    p.harness.to_string(),
                    p.label.to_string(),
                    p.status,
                    p.ts,
                );
                info.active_since_ms = Some(p.ts);
                info
            },
            |info, _| {
                info.harness = p.harness.to_string();
                info.status = p.status;
                if p.clear_exit_code {
                    info.last_exit_code = None;
                    info.bash_error_streak = 0;
                }
                if p.clear_output_tail {
                    info.output_tail = None;
                }
                if p.status == AgentStatus::Blocked {
                    info.blocked_reason = p.blocked_reason.clone();
                } else {
                    info.blocked_reason = None;
                    if p.clear_active_tool
                        || matches!(p.status, AgentStatus::Done | AgentStatus::Idle)
                    {
                        info.active_tool = None;
                        info.active_path = None;
                        info.active_since_ms = None;
                    }
                }
                if p.active_tool.is_some() {
                    let tool_or_path_changed =
                        info.active_tool != p.active_tool || info.active_path != p.active_path;
                    info.active_tool = p.active_tool.clone();
                    info.active_path = p.active_path.clone();
                    if tool_or_path_changed || info.active_since_ms.is_none() {
                        info.active_since_ms = Some(p.ts);
                    }
                } else if p.active_path.is_some() {
                    info.active_path = p.active_path.clone();
                }
                info.updated_at_ms = p.ts;
                true
            },
        )
        .await;
}
