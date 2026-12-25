use std::io::{BufRead, BufReader, Read};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use pulse_protocol::{DiffBase, FileInspectResponse, SnapshotResponse, StreamEvent, TreeResponse};
use rune::AppHandle;

use crate::state::{AppState, HostConnStatus};

use super::HostConfig;
use super::actions::{copy_to_system_clipboard, focus_in_herdr, open_in_zed};

#[derive(Clone, Debug)]
pub enum WorkerCmd {
    FetchFile {
        host_id: String,
        path: String,
        diff_base: DiffBase,
    },
    FetchTree {
        host_id: String,
        root_path: String,
        subdir_rel: Option<String>,
        depth: usize,
        request_gen: u64,
    },
    FocusHerdr {
        host_id: String,
        terminal_id: Option<String>,
        pane_id: Option<String>,
    },
    OpenInZed {
        host_id: String,
        path: String,
        line: Option<u32>,
    },
    CopyClipboard(String),
    RetryHost {
        host_id: String,
    },
    ResyncAll,
}

pub fn spawn_network_workers(
    hosts: Vec<HostConfig>,
    handle: AppHandle<AppState>,
) -> mpsc::Sender<WorkerCmd> {
    let (cmd_tx, cmd_rx) = mpsc::channel::<WorkerCmd>();
    let (sse_tx, sse_rx) = mpsc::channel::<(String, StreamEvent)>();

    let batch_handle = handle.clone();
    std::thread::Builder::new()
        .name("pulse-sse-batch".to_string())
        .spawn(move || run_sse_batcher(sse_rx, batch_handle))
        .ok();

    for host in hosts.iter().cloned() {
        let h_handle = handle.clone();
        let h_sse_tx = sse_tx.clone();
        std::thread::Builder::new()
            .name(format!("sse-{}", host.id))
            .spawn(move || run_host_sse_loop(host, h_handle, h_sse_tx))
            .ok();
    }

    std::thread::Builder::new()
        .name("pulse-rpc".to_string())
        .spawn(move || run_rpc_worker(hosts, cmd_rx, handle))
        .ok();

    cmd_tx
}

fn run_sse_batcher(rx: mpsc::Receiver<(String, StreamEvent)>, handle: AppHandle<AppState>) {
    let batch_window = Duration::from_millis(20);
    while let Ok(first) = rx.recv() {
        if let (hid, StreamEvent::Heartbeat { server_time_ms, .. }) = first {
            handle.update_if(move |st, _tx| {
                st.record_heartbeat(&hid, server_time_ms);
                false
            });
            continue;
        }
        let mut batch = Vec::with_capacity(8);
        batch.push(first);
        let deadline = Instant::now() + batch_window;
        while batch.len() < 64 {
            let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            match rx.recv_timeout(rem) {
                Ok(item) => batch.push(item),
                Err(_) => break,
            }
        }
        handle.update_if(move |st, tx| {
            if st.apply_stream_batch(batch) {
                tx.animated();
                true
            } else {
                false
            }
        });
    }
}

fn http_client(timeout_secs: u64) -> rune_http::Client {
    let cfg = rune_http::ClientConfig {
        connect_timeout: Some(Duration::from_secs(3)),
        header_timeout: Some(Duration::from_secs(5)),
        timeout: Some(Duration::from_secs(timeout_secs)),
        ..Default::default()
    };
    rune_http::Client::with_config(cfg)
}

fn build_get(url: &str, token: Option<&str>) -> rune_http::Request {
    let mut req = rune_http::Request::get(url);
    if let Some(tok) = token {
        req = req.header("Authorization", format!("Bearer {tok}"));
    }
    req
}

fn read_body_capped(resp: rune_http::Response, max_bytes: u64) -> Option<Vec<u8>> {
    let mut buf = Vec::new();
    resp.into_body()
        .take(max_bytes)
        .read_to_end(&mut buf)
        .ok()?;
    Some(buf)
}

fn fetch_snapshot(client: &rune_http::Client, host: &HostConfig) -> Option<SnapshotResponse> {
    let url = format!("{}/snapshot", host.url.trim_end_matches('/'));
    let req = build_get(&url, host.bearer_token.as_deref());
    let resp = client.send(&req).ok()?;
    if resp.status() != 200 {
        return None;
    }
    let bytes = read_body_capped(resp, 8 * 1024 * 1024)?;
    serde_json::from_slice::<SnapshotResponse>(&bytes).ok()
}

fn run_host_sse_loop(
    host: HostConfig,
    handle: AppHandle<AppState>,
    sse_tx: mpsc::Sender<(String, StreamEvent)>,
) {
    let mut backoff = Duration::from_secs(1);

    loop {
        let snap_client = http_client(8);
        if let Some(snap) = fetch_snapshot(&snap_client, &host) {
            let hid = host.id.clone();
            handle.update(move |st, _tx| {
                st.apply_snapshot(&hid, snap);
            });
            backoff = Duration::from_secs(1);
        } else {
            let hid = host.id.clone();
            handle.update(move |st, _tx| {
                st.set_host_status(&hid, HostConnStatus::Offline);
            });
            std::thread::sleep(backoff);
            backoff = (backoff * 2).min(Duration::from_secs(15));
            continue;
        }

        let ev_url = format!("{}/events", host.url.trim_end_matches('/'));
        let ev_req =
            build_get(&ev_url, host.bearer_token.as_deref()).header("Accept", "text/event-stream");
        let sse_client = http_client(3600);
        if let Ok(resp) = sse_client.send(&ev_req)
            && resp.status() == 200
        {
            let hid_conn = host.id.clone();
            handle.update(move |st, _tx| {
                st.set_host_status(&hid_conn, HostConnStatus::Connected);
            });
            let reader = BufReader::new(resp.into_body());
            for line_res in reader.lines() {
                let Ok(line) = line_res else {
                    break;
                };
                if let Some(data) = line.strip_prefix("data:") {
                    let trimmed = data.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    if let Ok(ev) = serde_json::from_str::<StreamEvent>(trimmed) {
                        let _ = sse_tx.send((host.id.clone(), ev));
                    }
                }
            }
        }

        let hid = host.id.clone();
        handle.update(move |st, _tx| {
            st.set_host_status(&hid, HostConnStatus::Reconnecting);
        });
        std::thread::sleep(backoff);
        backoff = (backoff * 2).min(Duration::from_secs(10));
    }
}

fn url_encode_query(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                out.push(b as char);
            }
            _ => {
                use std::fmt::Write;
                let _ = write!(&mut out, "%{b:02X}");
            }
        }
    }
    out
}

fn run_rpc_worker(
    hosts: Vec<HostConfig>,
    rx: mpsc::Receiver<WorkerCmd>,
    handle: AppHandle<AppState>,
) {
    let client = http_client(10);
    while let Ok(cmd) = rx.recv() {
        match cmd {
            WorkerCmd::FetchFile {
                host_id,
                path,
                diff_base,
            } => {
                let Some(host) = hosts.iter().find(|h| h.id == host_id).cloned() else {
                    continue;
                };
                let handle_c = handle.clone();
                std::thread::spawn(move || {
                    let client = http_client(8);
                    let diff_q = match diff_base {
                        DiffBase::Session => "session",
                        DiffBase::Head => "head",
                        DiffBase::Turn => "turn",
                    };
                    let url = format!(
                        "{}/file?path={}&diff={diff_q}",
                        host.url.trim_end_matches('/'),
                        url_encode_query(&path)
                    );
                    let req = build_get(&url, host.bearer_token.as_deref());
                    let result = client
                        .send(&req)
                        .ok()
                        .filter(|r| r.status() == 200)
                        .and_then(|r| read_body_capped(r, 4 * 1024 * 1024))
                        .and_then(|b| serde_json::from_slice::<FileInspectResponse>(&b).ok());

                    handle_c.update(move |st, _tx| {
                        st.apply_file_inspect(&host_id, &path, diff_base, result);
                    });
                });
            }
            WorkerCmd::FetchTree {
                host_id,
                root_path,
                subdir_rel,
                depth,
                request_gen,
            } => {
                let Some(host) = hosts.iter().find(|h| h.id == host_id).cloned() else {
                    continue;
                };
                let handle_c = handle.clone();
                std::thread::spawn(move || {
                    let client = http_client(8);
                    let target_path = match subdir_rel.as_deref() {
                        Some(sub) if !sub.trim_matches('/').is_empty() => format!(
                            "{}/{}",
                            root_path.trim_end_matches('/'),
                            sub.trim_matches('/')
                        ),
                        _ => root_path.clone(),
                    };
                    let url = format!(
                        "{}/tree?path={}&depth={depth}",
                        host.url.trim_end_matches('/'),
                        url_encode_query(&target_path)
                    );
                    let req = build_get(&url, host.bearer_token.as_deref());
                    let result = client
                        .send(&req)
                        .ok()
                        .filter(|r| r.status() == 200)
                        .and_then(|r| read_body_capped(r, 4 * 1024 * 1024))
                        .and_then(|b| serde_json::from_slice::<TreeResponse>(&b).ok());

                    handle_c.update(move |st, tx| {
                        st.apply_tree_inspect(
                            crate::state::inspector_state::TreeInspectUpdate {
                                host_id: &host_id,
                                root_path: &root_path,
                                subdir_rel: subdir_rel.as_deref(),
                                depth,
                                request_gen,
                                resp: result,
                            },
                            tx,
                        );
                    });
                });
            }
            WorkerCmd::FocusHerdr {
                host_id,
                terminal_id,
                pane_id,
            } => {
                let Some(host) = hosts.iter().find(|h| h.id == host_id) else {
                    continue;
                };
                focus_in_herdr(host, terminal_id.as_deref(), pane_id.as_deref(), &client);
            }
            WorkerCmd::OpenInZed {
                host_id,
                path,
                line,
            } => {
                let Some(host) = hosts.iter().find(|h| h.id == host_id) else {
                    continue;
                };
                open_in_zed(host, &path, line);
            }
            WorkerCmd::CopyClipboard(text) => {
                copy_to_system_clipboard(&text);
            }
            WorkerCmd::RetryHost { host_id } => {
                if let Some(host) = hosts.iter().find(|h| h.id == host_id)
                    && let Some(snap) = fetch_snapshot(&client, host)
                {
                    handle.update(move |st, _tx| {
                        st.apply_snapshot(&host_id, snap);
                    });
                }
            }
            WorkerCmd::ResyncAll => {
                for host in &hosts {
                    if let Some(snap) = fetch_snapshot(&client, host) {
                        let hid = host.id.clone();
                        handle.update(move |st, tx| {
                            tx.animated();
                            st.apply_snapshot(&hid, snap);
                        });
                    }
                }
            }
        }
    }
}
