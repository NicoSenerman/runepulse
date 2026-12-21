use std::path::Path;

use pulse_protocol::{AgentStatus, PulseAction, SubagentInfo};
use serde_json::Value;

const MAX_OUTPUT_TAIL_BYTES: usize = 4096;
const MAX_OUTPUT_TAIL_LINES: usize = 25;

#[derive(Debug, PartialEq)]
pub enum EnvelopeAction {
    Harness(String),
    Frame(Value),
    Ignore,
}

pub fn unwrap_envelope(v: Value) -> EnvelopeAction {
    if let Some(d_kind) = v.get("_pitui_daemon").and_then(Value::as_str) {
        return match d_kind {
            "harness" => v
                .get("harness")
                .and_then(|h| h.get("id").or_else(|| h.get("kind")))
                .and_then(Value::as_str)
                .map(|id| EnvelopeAction::Harness(id.to_string()))
                .unwrap_or(EnvelopeAction::Ignore),
            "frame" => match v.get("data") {
                Some(d) if d.is_object() => EnvelopeAction::Frame(d.clone()),
                Some(Value::String(raw)) => serde_json::from_str::<Value>(raw)
                    .map(EnvelopeAction::Frame)
                    .unwrap_or(EnvelopeAction::Ignore),
                _ => EnvelopeAction::Ignore,
            },
            _ => EnvelopeAction::Ignore,
        };
    }

    if let Some(raw_frame) = v.get("frame").and_then(Value::as_str) {
        return serde_json::from_str::<Value>(raw_frame)
            .map(EnvelopeAction::Frame)
            .unwrap_or(EnvelopeAction::Ignore);
    }
    if let Some(obj_frame) = v.get("frame").filter(|f| f.is_object()) {
        return EnvelopeAction::Frame(obj_frame.clone());
    }
    if let Some(obj_data) = v.get("data").filter(|d| d.is_object()) {
        return EnvelopeAction::Frame(obj_data.clone());
    }
    EnvelopeAction::Frame(v)
}

pub fn is_blocking_ui_request(payload: &Value) -> bool {
    let Some(method) = payload.get("method").and_then(Value::as_str) else {
        return false;
    };
    let lower = method.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "confirm"
            | "select"
            | "input"
            | "prompt"
            | "ask"
            | "approve"
            | "permission"
            | "dialog"
            | "question"
            | "elicitation"
    ) || lower.contains("confirm")
        || lower.contains("prompt")
        || lower.contains("permission")
        || lower.contains("approve")
        || lower.contains("question")
}

pub fn classify_tool<F>(
    tool_name: &str,
    args: Option<&Value>,
    is_error: bool,
    base_dir: Option<&str>,
    home_dir: &Path,
    path_exists: F,
) -> (PulseAction, Option<String>, Option<u32>, Option<u32>)
where
    F: Fn(&str) -> bool,
{
    let lower = tool_name.to_ascii_lowercase();
    let path = args.and_then(|a| extract_path_arg(a, base_dir, home_dir));
    let line_start = args.and_then(|a| {
        a.get("StartLine")
            .or_else(|| a.get("start_line"))
            .or_else(|| a.get("offset"))
            .or_else(|| a.get("line"))
            .and_then(Value::as_u64)
            .map(|n| n as u32)
    });
    let line_end = args.and_then(|a| {
        a.get("EndLine")
            .or_else(|| a.get("end_line"))
            .and_then(Value::as_u64)
            .map(|n| n as u32)
    });

    let action = if lower.contains("delete") || lower.contains("remove") {
        PulseAction::Delete
    } else if lower.contains("write") || lower.contains("create") {
        if path.as_deref().is_some_and(path_exists) {
            PulseAction::Edit
        } else {
            PulseAction::Create
        }
    } else if lower.contains("edit") || lower.contains("patch") || lower.contains("replace") {
        PulseAction::Edit
    } else if lower.contains("read") || lower.contains("view") {
        PulseAction::Read
    } else if lower.contains("grep")
        || lower.contains("find")
        || lower.contains("search")
        || lower.contains("glob")
        || lower.contains("list")
    {
        PulseAction::Search
    } else if lower.contains("bash")
        || lower.contains("command")
        || lower.contains("exec")
        || lower.contains("shell")
    {
        if is_error {
            PulseAction::BashError
        } else {
            PulseAction::BashOk
        }
    } else if path.is_some() {
        PulseAction::Read
    } else {
        PulseAction::Search
    };

    (action, path, line_start, line_end)
}

fn extract_path_arg(args: &Value, base_dir: Option<&str>, home_dir: &Path) -> Option<String> {
    for key in [
        "Path",
        "path",
        "file_path",
        "filePath",
        "TargetFile",
        "target_file",
        "AbsolutePath",
        "SearchPath",
        "DirectoryPath",
    ] {
        if let Some(raw) = args.get(key).and_then(Value::as_str) {
            let s = raw.trim();
            if s.is_empty() {
                continue;
            }
            if s.starts_with('/') {
                return Some(s.to_string());
            }
            if let Some(rest) = s.strip_prefix("~/") {
                return Some(home_dir.join(rest).to_string_lossy().into_owned());
            }
            if let Some(base) = base_dir {
                return Some(Path::new(base).join(s).to_string_lossy().into_owned());
            }
        }
    }
    None
}

pub fn extract_tool_result_tail(payload: &Value, is_error: bool) -> (Option<i32>, Option<String>) {
    let result = payload.get("result");
    let exit_code = result
        .and_then(|r| r.get("details").or(Some(r)))
        .and_then(|d| d.get("exitCode").or_else(|| d.get("exit_code")))
        .and_then(Value::as_i64)
        .map(|n| n as i32);

    let mut raw_text = String::new();
    if let Some(content) = result
        .and_then(|r| r.get("content"))
        .and_then(Value::as_array)
    {
        for item in content {
            if let Some(t) = item.get("text").and_then(Value::as_str) {
                raw_text.push_str(t);
                raw_text.push('\n');
            }
        }
    } else if let Some(s) = result.and_then(Value::as_str) {
        raw_text.push_str(s);
    }

    if raw_text.trim().is_empty() && !is_error {
        return (exit_code, None);
    }

    let lines: Vec<&str> = raw_text.lines().collect();
    let start = lines.len().saturating_sub(MAX_OUTPUT_TAIL_LINES);
    let mut tail = lines[start..].join("\n");
    if tail.len() > MAX_OUTPUT_TAIL_BYTES {
        let mut idx = tail.len() - MAX_OUTPUT_TAIL_BYTES;
        while !tail.is_char_boundary(idx) && idx < tail.len() {
            idx += 1;
        }
        tail = tail[idx..].to_string();
    }
    (exit_code, if tail.is_empty() { None } else { Some(tail) })
}

pub fn extract_subagents_snapshot(payload: &Value, ts_ms: u64) -> Option<Vec<SubagentInfo>> {
    let data = payload
        .get("event")
        .or_else(|| payload.get("data"))
        .or_else(|| payload.get("entry").and_then(|e| e.get("data")))?;
    let list = data
        .get("agents")
        .or_else(|| data.get("subagents"))
        .and_then(Value::as_array)?;
    let mut out = Vec::new();
    for item in list {
        let Some(id) = item.get("id").and_then(Value::as_str) else {
            continue;
        };
        let status = if let Some(s) = item.get("status").and_then(Value::as_str) {
            match s {
                "running" | "queued" | "working" => AgentStatus::Working,
                "blocked" => AgentStatus::Blocked,
                "completed" | "done" => AgentStatus::Done,
                _ => AgentStatus::Idle,
            }
        } else if item.get("error").is_some_and(|e| !e.is_null()) {
            AgentStatus::Blocked
        } else if item.get("completedAt").is_some_and(|c| !c.is_null()) {
            AgentStatus::Done
        } else {
            AgentStatus::Working
        };
        let active_tool = item
            .get("activeTool")
            .and_then(Value::as_str)
            .map(String::from)
            .or_else(|| {
                item.get("activeTools")
                    .and_then(Value::as_array)
                    .and_then(|arr| arr.first())
                    .and_then(Value::as_str)
                    .map(String::from)
            });
        out.push(SubagentInfo {
            id: id.to_string(),
            role: item
                .get("role")
                .or_else(|| item.get("description"))
                .or_else(|| item.get("name"))
                .and_then(Value::as_str)
                .map(String::from),
            status,
            active_tool,
            active_path: item
                .get("activePath")
                .and_then(Value::as_str)
                .map(String::from),
            updated_at_ms: ts_ms,
        });
    }
    Some(out)
}

pub fn short_path(p: &str) -> &str {
    p.rsplit('/').next().unwrap_or(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_interactive_ui_requests_do_not_block() {
        let set_status: Value = serde_json::from_str(
            r#"{"id":"acp-mode-status","method":"setStatus","statusKey":"acp-mode","statusText":"AUTO","type":"extension_ui_request"}"#,
        )
        .unwrap();
        assert!(!is_blocking_ui_request(&set_status));

        let confirm: Value = serde_json::from_str(
            r#"{"id":"p1","method":"confirm","title":"Run migration?","type":"extension_ui_request"}"#,
        )
        .unwrap();
        assert!(is_blocking_ui_request(&confirm));
    }

    #[test]
    fn classify_tool_handles_tilde_relative_and_create_vs_edit() {
        let args: Value = serde_json::from_str(r#"{"path":"src/lib.rs"}"#).unwrap();
        let (act, path, _, _) = classify_tool(
            "edit",
            Some(&args),
            false,
            Some("/tmp/repo"),
            Path::new("/home/u"),
            |_| true,
        );
        assert_eq!(act, PulseAction::Edit);
        assert_eq!(path.as_deref(), Some("/tmp/repo/src/lib.rs"));

        let tilde: Value = serde_json::from_str(r#"{"path":"~/proj/new.rs"}"#).unwrap();
        let (act2, path2, _, _) = classify_tool(
            "write_file",
            Some(&tilde),
            false,
            None,
            Path::new("/home/u"),
            |_| false,
        );
        assert_eq!(act2, PulseAction::Create);
        assert_eq!(path2.as_deref(), Some("/home/u/proj/new.rs"));
    }

    #[test]
    fn unwraps_daemon_envelopes() {
        let h: Value =
            serde_json::from_str(r#"{"_pitui_daemon":"harness","harness":{"id":"codex"}}"#)
                .unwrap();
        assert_eq!(unwrap_envelope(h), EnvelopeAction::Harness("codex".into()));

        let f: Value = serde_json::from_str(
            r#"{"_pitui_daemon":"frame","data":"{\"type\":\"agent_start\"}"}"#,
        )
        .unwrap();
        assert!(
            matches!(unwrap_envelope(f), EnvelopeAction::Frame(v) if v["type"] == "agent_start")
        );
    }
}
