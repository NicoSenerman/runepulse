mod events;
mod ignore_cache;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use pulse_protocol::PulseAction;
use tokio::sync::mpsc;

use crate::git::{check_ignored_batch_blocking, find_git_root, repo_branch_and_status_numstat};
use crate::noise::is_fs_only_noise_path;
use crate::state::{AppState, BULK_THRESHOLD};

use events::{flush_coalesced_batch, handle_raw_fs_event, queue_synthetic_event};
use ignore_cache::{RepoIgnoreCache, collect_watchable_dirs};

const MAX_DIRS_PER_REPO: usize = 450;
const COALESCE_TICK_MS: u64 = 150;

enum WatchCmd {
    AddSubtree { path: PathBuf, scan_new_files: bool },
    RemoveDir(PathBuf),
}

pub fn spawn_watcher_and_git_worker(
    state: Arc<AppState>,
    mut repo_watch_rx: mpsc::UnboundedReceiver<PathBuf>,
    mut git_rx: mpsc::UnboundedReceiver<PathBuf>,
) {
    let (fs_tx, mut fs_rx) = mpsc::unbounded_channel::<Event>();
    let (synth_tx, mut synth_rx) = mpsc::unbounded_channel::<(PathBuf, PulseAction)>();
    let (watch_cmd_tx, mut watch_cmd_rx) = mpsc::unbounded_channel::<WatchCmd>();
    let watched_dirs_shared: Arc<RwLock<HashSet<PathBuf>>> = Arc::new(RwLock::new(HashSet::new()));

    let watcher_res = notify::recommended_watcher(move |res: Result<Event, notify::Error>| {
        if let Ok(ev) = res {
            let _ = fs_tx.send(ev);
        }
    });

    // Filtered non-recursive notify watch manager with unwatch/re-watch support
    let state_w = Arc::clone(&state);
    let watched_dirs_mgr = Arc::clone(&watched_dirs_shared);
    let synth_tx_mgr = synth_tx.clone();
    tokio::spawn(async move {
        let mut watcher: Option<RecommendedWatcher> = watcher_res.ok();
        let mut watched_repos: HashSet<PathBuf> = HashSet::new();
        loop {
            tokio::select! {
                Some(root) = repo_watch_rx.recv() => {
                    if watched_repos.contains(&root) {
                        continue;
                    }
                    if watched_repos.len() >= state_w.config.max_watched_repos {
                        state_w.trigger_git_refresh_root(root);
                        continue;
                    }
                    let root_c = root.clone();
                    let dirs = tokio::task::spawn_blocking(move || {
                        let git_r = find_git_root(&root_c);
                        collect_watchable_dirs(git_r.as_deref(), &root_c, MAX_DIRS_PER_REPO)
                    })
                    .await
                    .unwrap_or_default();
                    let count = attach_watches(&mut watcher, &watched_dirs_mgr, dirs);
                    watched_repos.insert(root.clone());
                    tracing::info!(root = %root.display(), dirs = count, "watching repo root (filtered + gitignore)");
                    state_w.trigger_git_refresh_root(root);
                }
                Some(cmd) = watch_cmd_rx.recv() => match cmd {
                    WatchCmd::AddSubtree { path: subdir, scan_new_files } => {
                        if is_fs_only_noise_path(&subdir) {
                            continue;
                        }
                        let already = watched_dirs_mgr
                            .read()
                            .map(|g| g.contains(&subdir))
                            .unwrap_or(false);
                        if already {
                            continue;
                        }
                        let sub_c = subdir.clone();
                        let dirs = tokio::task::spawn_blocking(move || {
                            let git_r = find_git_root(&sub_c);
                            if let Some(ref gr) = git_r
                                && let Ok(rel) = sub_c.strip_prefix(gr)
                            {
                                let rel_s = format!("{}/", rel.to_string_lossy());
                                if !check_ignored_batch_blocking(gr, &[rel_s]).is_empty() {
                                    return Vec::new();
                                }
                            }
                            collect_watchable_dirs(git_r.as_deref(), &sub_c, 64)
                        })
                        .await
                        .unwrap_or_default();
                        let repo_budget = if let Some(gr) = find_git_root(&subdir) {
                            let current_for_repo = watched_dirs_mgr
                                .read()
                                .map(|g| g.iter().filter(|d| d.starts_with(&gr)).count())
                                .unwrap_or(0);
                            MAX_DIRS_PER_REPO.saturating_sub(current_for_repo)
                        } else {
                            64
                        };
                        let bounded_dirs: Vec<PathBuf> = dirs.into_iter().take(repo_budget).collect();
                        attach_watches(&mut watcher, &watched_dirs_mgr, bounded_dirs.clone());
                        if scan_new_files && !bounded_dirs.is_empty() {
                            // Catch files written inside a brand-new folder during the async watch
                            // attach window; route through the coalescer so `.gitignore`, dedup,
                            // and `BULK_THRESHOLD` still apply cleanly.
                            let max_scan = BULK_THRESHOLD + 2;
                            let found = tokio::task::spawn_blocking(move || {
                                let mut out = Vec::new();
                                for dir in bounded_dirs {
                                    let Ok(rd) = std::fs::read_dir(&dir) else {
                                        continue;
                                    };
                                    for entry in rd.flatten() {
                                        if out.len() >= max_scan {
                                            return out;
                                        }
                                        let Ok(ft) = entry.file_type() else {
                                            continue;
                                        };
                                        if !ft.is_file() {
                                            continue;
                                        }
                                        let p = entry.path();
                                        if !is_fs_only_noise_path(&p) {
                                            out.push(p);
                                        }
                                    }
                                }
                                out
                            })
                            .await
                            .unwrap_or_default();
                            for p in found {
                                let _ = synth_tx_mgr.send((p, PulseAction::Create));
                            }
                        }
                    }
                    WatchCmd::RemoveDir(dir) => {
                        let stale: Vec<PathBuf> = watched_dirs_mgr
                            .write()
                            .map(|mut g| {
                                let matches: Vec<PathBuf> = g
                                    .iter()
                                    .filter(|p| *p == &dir || p.starts_with(&dir))
                                    .cloned()
                                    .collect();
                                for m in &matches {
                                    g.remove(m);
                                }
                                matches
                            })
                            .unwrap_or_default();
                        if let Some(ref mut w) = watcher {
                            for m in stale {
                                let _ = w.unwatch(&m);
                            }
                        }
                    }
                },
                else => break,
            }
        }
    });

    // Filesystem event processor with 150ms per-path coalescer + cached .gitignore batch filter
    let state_fs = Arc::clone(&state);
    let watched_dirs_fs = Arc::clone(&watched_dirs_shared);
    tokio::spawn(async move {
        let mut pending: HashMap<PathBuf, PulseAction> = HashMap::new();
        let mut ignore_caches: HashMap<PathBuf, RepoIgnoreCache> = HashMap::new();
        let mut flush_tick = tokio::time::interval(Duration::from_millis(COALESCE_TICK_MS));
        flush_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        loop {
            tokio::select! {
                Some(ev) = fs_rx.recv() => {
                    handle_raw_fs_event(
                        ev,
                        &watched_dirs_fs,
                        &watch_cmd_tx,
                        &mut pending,
                        &mut ignore_caches,
                    );
                }
                Some((path, action)) = synth_rx.recv() => {
                    queue_synthetic_event(&mut pending, path, action);
                }
                _ = flush_tick.tick() => {
                    if pending.is_empty() {
                        continue;
                    }
                    let batch = std::mem::take(&mut pending);
                    flush_coalesced_batch(&state_fs, batch, &mut ignore_caches).await;
                }
                else => break,
            }
        }
    });

    // Debounced git worker (`--no-optional-locks`)
    let state_git = Arc::clone(&state);
    tokio::spawn(async move {
        let mut pending: HashMap<PathBuf, Instant> = HashMap::new();
        let mut tick = tokio::time::interval(Duration::from_millis(400));
        loop {
            tokio::select! {
                Some(root) = git_rx.recv() => {
                    pending.insert(root, Instant::now());
                }
                _ = tick.tick() => {
                    let ready: Vec<PathBuf> = pending
                        .iter()
                        .filter(|(_, at)| at.elapsed() >= Duration::from_millis(500))
                        .map(|(p, _)| p.clone())
                        .collect();
                    for root in ready {
                        pending.remove(&root);
                        refresh_repo_git_stats(&state_git, &root).await;
                    }
                }
            }
        }
    });
}

fn attach_watches(
    watcher: &mut Option<RecommendedWatcher>,
    watched_dirs: &Arc<RwLock<HashSet<PathBuf>>>,
    dirs: Vec<PathBuf>,
) -> usize {
    let Some(w) = watcher.as_mut() else {
        return 0;
    };
    let mut count = 0usize;
    for d in dirs {
        let already = watched_dirs.read().map(|g| g.contains(&d)).unwrap_or(false);
        if already {
            continue;
        }
        match w.watch(&d, RecursiveMode::NonRecursive) {
            Ok(()) => {
                if let Ok(mut g) = watched_dirs.write() {
                    g.insert(d);
                }
                count += 1;
            }
            Err(e) => {
                if matches!(e.kind, notify::ErrorKind::MaxFilesWatch) {
                    tracing::warn!(dir = %d.display(), error = %e, "inotify watch limit reached");
                    break;
                }
                tracing::debug!(dir = %d.display(), error = %e, "skipping transient watch error");
            }
        }
    }
    count
}

pub async fn refresh_repo_git_stats(state: &Arc<AppState>, root: &Path) {
    let root_owned = root.to_path_buf();
    let canon_root = tokio::task::spawn_blocking(move || {
        std::fs::canonicalize(&root_owned).unwrap_or(root_owned)
    })
    .await
    .unwrap_or_else(|_| root.to_path_buf());

    let Some((branch, stats)) = repo_branch_and_status_numstat(&canon_root).await else {
        return;
    };
    state.apply_git_stats(&canon_root, branch, stats).await;
}
