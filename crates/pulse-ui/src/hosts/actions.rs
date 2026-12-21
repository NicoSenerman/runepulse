use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use pulse_protocol::FocusRequest;

use super::HostConfig;

fn is_local_host(host: &HostConfig) -> bool {
    host.zed_ssh.is_none()
        || host.url.starts_with("http://127.0.0.1")
        || host.url.starts_with("http://localhost")
        || host.url.starts_with("http://[::1]")
}

fn format_zed_target(host: &HostConfig, path: &str, line: Option<u32>) -> String {
    if let Some(ref ssh) = host.zed_ssh {
        let sep = if path.starts_with('/') { "" } else { "/" };
        match line {
            Some(l) if l > 0 => format!("ssh://{ssh}{sep}{path}:{l}"),
            _ => format!("ssh://{ssh}{sep}{path}"),
        }
    } else {
        match line {
            Some(l) if l > 0 => format!("{path}:{l}"),
            _ => path.to_string(),
        }
    }
}

pub fn open_in_zed(host: &HostConfig, path: &str, line: Option<u32>) {
    let target = format_zed_target(host, path, line);
    let mut candidates: Vec<String> = Vec::with_capacity(4);
    for env_key in ["RUNEPULSE_EDITOR", "RUNEPULSE_ZED_BIN"] {
        if let Ok(env_bin) = std::env::var(env_key)
            && !env_bin.trim().is_empty()
        {
            candidates.push(env_bin);
        }
    }
    candidates.push("zeditor".to_string());
    candidates.push("zed".to_string());

    let mut last_err = None;
    for bin in &candidates {
        match Command::new(bin)
            .arg(&target)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(_) => return,
            Err(err) => last_err = Some((bin.as_str(), err)),
        }
    }
    if let Some((bin, err)) = last_err {
        eprintln!("[runepulse] failed to launch Zed ({bin}) for {target}: {err}");
    }
}

fn format_herdr_addr(host: &HostConfig, id: &str) -> String {
    if id.contains('/') || is_local_host(host) {
        id.to_string()
    } else {
        format!("{}/{id}", host.id)
    }
}

fn resolve_herdr_app_bin() -> Option<PathBuf> {
    if let Ok(env_bin) = std::env::var("HERDR_APP_BIN")
        && !env_bin.trim().is_empty()
    {
        return Some(PathBuf::from(env_bin));
    }
    if let Some(home) = std::env::var_os("HOME") {
        let local = PathBuf::from(home).join(".local/bin/herdr-app");
        if local.is_file() {
            return Some(local);
        }
    }
    Some(PathBuf::from("herdr-app"))
}

fn run_herdr_do(bin: &PathBuf, args: &[&str]) -> Result<bool, std::io::Error> {
    Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
}

pub fn focus_in_herdr(
    host: &HostConfig,
    terminal_id: Option<&str>,
    pane_id: Option<&str>,
    client: &rune_http::Client,
) {
    if let Some(bin) = resolve_herdr_app_bin() {
        let mut invoked = false;
        let mut ok = false;

        if let Some(tid) = terminal_id {
            let addr = format_herdr_addr(host, tid);
            match run_herdr_do(&bin, &["do", "pane.focus", "--terminal", &addr]) {
                Ok(true) => {
                    invoked = true;
                    ok = true;
                }
                Ok(false) => {
                    invoked = true;
                    if let Ok(true) =
                        run_herdr_do(&bin, &["do", "agent.focus", "--terminal", &addr])
                    {
                        ok = true;
                    }
                }
                Err(_) => {}
            }
        }
        if !ok && let Some(pid) = pane_id {
            let addr = format_herdr_addr(host, pid);
            match run_herdr_do(&bin, &["do", "pane.focus", "--pane", &addr]) {
                Ok(true) => {
                    invoked = true;
                    ok = true;
                }
                Ok(false) => {
                    invoked = true;
                }
                Err(_) => {}
            }
        }
        if ok {
            let _ = Command::new("hyprctl")
                .args(["dispatch", "focuswindow", "class:herdr-app"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            return;
        }
        if invoked {
            eprintln!(
                "[runepulse] herdr-app could not focus target on {} (terminal={terminal_id:?}, pane={pane_id:?})",
                host.id
            );
            return;
        }
    }

    // Fallback when local `herdr-app` is unavailable.
    let url = format!("{}/focus", host.url.trim_end_matches('/'));
    let body = serde_json::to_vec(&FocusRequest {
        terminal_id: terminal_id.map(str::to_string),
        pane_id: pane_id.map(str::to_string),
    })
    .unwrap_or_default();
    let mut req = rune_http::Request::post(&url)
        .header("Content-Type", "application/json")
        .body(body);
    if let Some(ref tok) = host.bearer_token {
        req = req.header("Authorization", format!("Bearer {tok}"));
    }
    let _ = client.send(&req);
}

fn pipe_to_clipboard(bin: &str, args: &[&str], text: &str) -> bool {
    let Ok(mut child) = Command::new(bin)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    if let Some(mut stdin) = child.stdin.take()
        && stdin.write_all(text.as_bytes()).is_err()
    {
        return false;
    }
    child.wait().is_ok_and(|s| s.success())
}

pub fn copy_to_system_clipboard(text: &str) {
    // Stdio::null() on stdout/stderr prevents wl-copy's forked daemon from holding pipes open.
    #[cfg(target_os = "macos")]
    if pipe_to_clipboard("pbcopy", &[], text) {
        return;
    }
    if pipe_to_clipboard("wl-copy", &[], text) {
        return;
    }
    if pipe_to_clipboard("xclip", &["-selection", "clipboard"], text) {
        return;
    }
    let _ = pipe_to_clipboard("xsel", &["--clipboard", "--input"], text);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_host(id: &str, url: &str, zed_ssh: Option<&str>) -> HostConfig {
        HostConfig {
            id: id.to_string(),
            label: id.to_string(),
            url: url.to_string(),
            zed_ssh: zed_ssh.map(str::to_string),
            bearer_token: None,
            bearer_token_env: None,
        }
    }

    #[test]
    fn zed_target_formats_remote_and_local_paths() {
        let remote = test_host("devbox", "http://devbox:7742", Some("devbox"));
        assert_eq!(
            format_zed_target(&remote, "/workspace/app.rs", Some(42)),
            "ssh://devbox/workspace/app.rs:42"
        );
        assert_eq!(
            format_zed_target(&remote, "/workspace/app.rs", None),
            "ssh://devbox/workspace/app.rs"
        );

        let local = test_host("local", "http://127.0.0.1:7742", None);
        assert_eq!(
            format_zed_target(&local, "/workspace/app.rs", Some(7)),
            "/workspace/app.rs:7"
        );
    }

    #[test]
    fn herdr_addr_prefixes_only_remote_unqualified_ids() {
        let remote = test_host("devbox", "http://devbox:7742", Some("devbox"));
        assert_eq!(format_herdr_addr(&remote, "t10g"), "devbox/t10g");
        assert_eq!(format_herdr_addr(&remote, "devbox/t10g"), "devbox/t10g");

        let local = test_host("local", "http://127.0.0.1:7742", None);
        assert_eq!(format_herdr_addr(&local, "t3k"), "t3k");
    }
}
