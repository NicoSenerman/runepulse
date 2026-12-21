use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;

use pulse_protocol::{AgentStatus, HookEvent, PulseAction};
use tokio::io::BufReader;
use tokio::net::{UnixListener, UnixStream};

use crate::config::DaemonConfig;
use crate::security::{MAX_SOCKET_LINE_BYTES, read_line_capped};
use crate::state::{AppState, FilePulseInput, default_agent_info, now_ms};

pub fn spawn_hook_socket(state: Arc<AppState>) -> PathBuf {
    let sock_path = DaemonConfig::hook_socket_path();
    let _ = std::fs::remove_file(&sock_path);
    if let Some(parent) = sock_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }

    let listener = match UnixListener::bind(&sock_path) {
        Ok(l) => {
            let _ = std::fs::set_permissions(&sock_path, std::fs::Permissions::from_mode(0o600));
            tracing::info!(path = %sock_path.display(), "hook socket listening");
            l
        }
        Err(e) => {
            tracing::warn!(path = %sock_path.display(), error = %e, "failed to bind hook socket");
            return sock_path;
        }
    };

    tokio::spawn(async move {
        loop {
            match listener.accept().await {
                Ok((stream, _)) => {
                    let st = Arc::clone(&state);
                    tokio::spawn(handle_hook_conn(stream, st));
                }
                Err(e) => {
                    tracing::debug!(error = %e, "hook socket accept error");
                    break;
                }
            }
        }
    });

    sock_path
}

pub async fn handle_hook_conn(stream: UnixStream, state: Arc<AppState>) {
    let mut reader = BufReader::new(stream);
    let mut buf = Vec::with_capacity(1024);
    while let Ok(Some(line)) = read_line_capped(&mut reader, &mut buf, MAX_SOCKET_LINE_BYTES).await
    {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(ev) = serde_json::from_str::<HookEvent>(trimmed) else {
            continue;
        };
        ingest_hook_event(&state, ev).await;
    }
}

pub async fn ingest_hook_event(state: &Arc<AppState>, ev: HookEvent) {
    let ts = ev.ts_ms.unwrap_or_else(now_ms);
    let agent_id = if let Some(ref tid) = ev.terminal_id {
        format!("hc:{tid}")
    } else if let Some(ref pid) = ev.pane_id {
        format!("pane:{pid}")
    } else if let Some(ref sid) = ev.session_id {
        format!("session:{sid}")
    } else {
        format!("hook:{}", ev.harness.as_deref().unwrap_or("agent"))
    };

    let harness = ev.harness.unwrap_or_else(|| "agent".to_string());
    let label = ev.agent_label.unwrap_or_else(|| agent_id.clone());

    // Validate path against PathJail before persisting onto AgentInfo.active_path
    let validated_path = ev
        .path
        .as_deref()
        .and_then(|p| state.jail.validate(p, true).ok())
        .map(|p| p.to_string_lossy().into_owned());

    let terminal_id = ev.terminal_id.clone();
    let pane_id = ev.pane_id.clone();
    let session_id = ev.session_id.clone();
    let exit_code = ev.exit_code;
    let output_tail = ev.output_tail.clone();
    let active_path_c = validated_path.clone();

    state
        .upsert_agent_with(
            &agent_id,
            || {
                let mut info = default_agent_info(
                    agent_id.clone(),
                    harness.clone(),
                    label.clone(),
                    AgentStatus::Working,
                    ts,
                );
                info.terminal_id = terminal_id.clone();
                info.pane_id = pane_id.clone();
                info.session_id = session_id.clone();
                info.active_since_ms = Some(ts);
                info
            },
            |info, _| {
                info.status = AgentStatus::Working;
                if let Some(ref p) = active_path_c {
                    info.active_path = Some(p.clone());
                }
                if let Some(code) = exit_code {
                    info.last_exit_code = Some(code);
                    if code == 0 {
                        info.bash_error_streak = 0;
                    } else {
                        info.bash_error_streak = info.bash_error_streak.saturating_add(1);
                    }
                } else if ev.action == PulseAction::BashError {
                    info.bash_error_streak = info.bash_error_streak.saturating_add(1);
                } else if ev.action == PulseAction::BashOk {
                    info.bash_error_streak = 0;
                }
                if let Some(ref tail) = output_tail {
                    info.output_tail = Some(tail.clone());
                }
                info.updated_at_ms = ts;
                true
            },
        )
        .await;

    let summary = ev
        .summary
        .unwrap_or_else(|| format!("{:?}", ev.action).to_lowercase());

    if let Some(ref path) = validated_path {
        state
            .record_file_pulse(FilePulseInput {
                raw_path: path,
                action: ev.action,
                agent_id: Some(agent_id),
                agent_label: Some(label),
                subagent_id: ev.subagent_id,
                line_start: ev.line_start,
                line_end: ev.line_end,
                summary,
                from_hook: true,
            })
            .await;
    } else if matches!(ev.action, PulseAction::BashOk | PulseAction::BashError) {
        state
            .record_non_file_event(
                ev.action,
                Some(agent_id),
                Some(label),
                ev.subagent_id,
                ev.exit_code,
                summary,
            )
            .await;
    }
}
