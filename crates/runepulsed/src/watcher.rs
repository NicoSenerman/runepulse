use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use notify::event::{CreateKind, ModifyKind, RemoveKind, RenameMode};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use pulse_protocol::PulseAction;
use tokio::sync::mpsc;

use crate::git::{
    check_ignored_batch, check_ignored_batch_blocking, find_git_root,
    repo_branch_and_status_numstat,
};
use crate::noise::{is_fs_ignored_dir_name, is_fs_only_noise_path};
use crate::state::{AppState, BULK_THRESHOLD, FilePulseInput};

const MAX_DIRS_PER_REPO: usize = 450;
const COALESCE_TICK_MS: u64 = 150;
const IGNORE_CACHE_TTL: Duration = Duration::from_secs(60);
const IGNORE_CACHE_MAX_ENTRIES: usize = 2048;

/// Collects non-ignored directories under `root` level-by-level, pruning both built-in noise dirs
/// and `.gitignore`-matched subtrees before descending so Linux inotify stays clean and fast.
fn collect_watchable_dirs(git_root: Option<&Path>, start: &Path, cap: usize) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut frontier: VecDeque<PathBuf> = VecDeque::new();
    frontier.push_back(start.to_path_buf());

    while !frontier.is_empty() && dirs.len() < cap {
        let level: Vec<PathBuf> = frontier.drain(..).collect();
        let mut next_candidates: Vec<PathBuf> = Vec::new();

        for dir in level {
            if dirs.len() >= cap {
                break;
            }
            dirs.push(dir.clone());
            let Ok(rd) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in rd.flatten() {
                let p = entry.path();
                let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if is_fs_ignored_dir_name(name) {
                    continue;
                }
                if let Ok(meta) = std::fs::symlink_metadata(&p)
                    && meta.is_dir()
                    && !meta.file_type().is_symlink()
                {
                    next_candidates.push(p);
                }
            }
        }

        if next_candidates.is_empty() {
            break;
        }

        // Batch-prune gitignored directories for this BFS level in one subprocess call
        let ignored_rels = if let Some(root) = git_root {
            let rels: Vec<String> = next_candidates
                .iter()
                .filter_map(|p| p.strip_prefix(root).ok())
                .map(|r| format!("{}/", r.to_string_lossy()))
                .collect();
            check_ignored_batch_blocking(root, &rels)
        } else {
            HashSet::new()
        };

        for cand in next_candidates {
            if let Some(root) = git_root
                && let Ok(rel) = cand.strip_prefix(root)
                && ignored_rels.contains(rel.to_string_lossy().as_ref())
            {
                continue;
            }
            frontier.push_back(cand);
        }
    }
    dirs
}

#[derive(Default)]
struct RepoIgnoreCache {
    entries: HashMap<String, (bool, Instant)>,
}

impl RepoIgnoreCache {
    fn get_fresh(&self, rel: &str, now: Instant) -> Option<bool> {
        let (ignored, at) = self.entries.get(rel)?;
        if now.duration_since(*at) <= IGNORE_CACHE_TTL {
            Some(*ignored)
        } else {
            None
        }
    }

    fn ancestor_ignored(&self, rel: &str, now: Instant) -> bool {
        let mut cur = Path::new(rel);
        while let Some(parent) = cur.parent() {
            let s = parent.to_string_lossy();
            if s.is_empty() {
                break;
            }
            if self.get_fresh(s.as_ref(), now) == Some(true) {
                return true;
            }
            cur = parent;
        }
        false
    }

    fn insert(&mut self, rel: String, ignored: bool, now: Instant) {
        if self.entries.len() >= IGNORE_CACHE_MAX_ENTRIES {
            self.entries
                .retain(|_, (_, at)| now.duration_since(*at) <= IGNORE_CACHE_TTL);
            if self.entries.len() >= IGNORE_CACHE_MAX_ENTRIES {
                self.entries.clear();
            }
        }
        self.entries.insert(rel, (ignored, now));
    }
}

enum WatchCmd {
    AddSubtree(PathBuf),
    RemoveDir(PathBuf),
}

fn coalesce_action(prev: PulseAction, next: PulseAction) -> PulseAction {
    match (prev, next) {
        (_, PulseAction::Delete) => PulseAction::Delete,
        (PulseAction::Create, PulseAction::Edit) => PulseAction::Create,
        _ => next,
    }
}

pub fn spawn_watcher_and_git_worker(
    state: Arc<AppState>,
    mut repo_watch_rx: mpsc::UnboundedReceiver<PathBuf>,
    mut git_rx: mpsc::UnboundedReceiver<PathBuf>,
) {
    let (fs_tx, mut fs_rx) = mpsc::unbounded_channel::<Event>();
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
                    WatchCmd::AddSubtree(subdir) => {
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
                        attach_watches(&mut watcher, &watched_dirs_mgr, dirs);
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

fn is_known_dir(watched_dirs: &Arc<RwLock<HashSet<PathBuf>>>, path: &Path) -> bool {
    watched_dirs
        .read()
        .map(|g| g.contains(path))
        .unwrap_or(false)
}

fn invalidate_if_gitignore(path: &Path, caches: &mut HashMap<PathBuf, RepoIgnoreCache>) {
    if path.file_name().and_then(|n| n.to_str()) == Some(".gitignore")
        && let Some(root) = find_git_root(path)
    {
        caches.remove(&root);
    }
}

fn queue_path(pending: &mut HashMap<PathBuf, PulseAction>, path: PathBuf, action: PulseAction) {
    if is_fs_only_noise_path(&path) {
        return;
    }
    pending
        .entry(path)
        .and_modify(|prev| *prev = coalesce_action(*prev, action))
        .or_insert(action);
}

fn handle_raw_fs_event(
    ev: Event,
    watched_dirs: &Arc<RwLock<HashSet<PathBuf>>>,
    watch_cmd_tx: &mpsc::UnboundedSender<WatchCmd>,
    pending: &mut HashMap<PathBuf, PulseAction>,
    ignore_caches: &mut HashMap<PathBuf, RepoIgnoreCache>,
) {
    match ev.kind {
        EventKind::Create(CreateKind::Folder) => {
            for p in ev.paths {
                if !is_fs_only_noise_path(&p) {
                    let _ = watch_cmd_tx.send(WatchCmd::AddSubtree(p));
                }
            }
        }
        EventKind::Remove(RemoveKind::Folder) => {
            for p in ev.paths {
                let _ = watch_cmd_tx.send(WatchCmd::RemoveDir(p));
            }
        }
        EventKind::Create(_) => {
            for p in ev.paths {
                invalidate_if_gitignore(&p, ignore_caches);
                if p.is_dir() {
                    if !is_fs_only_noise_path(&p) {
                        let _ = watch_cmd_tx.send(WatchCmd::AddSubtree(p));
                    }
                    continue;
                }
                queue_path(pending, p, PulseAction::Create);
            }
        }
        EventKind::Remove(_) => {
            for p in ev.paths {
                invalidate_if_gitignore(&p, ignore_caches);
                if is_known_dir(watched_dirs, &p) {
                    let _ = watch_cmd_tx.send(WatchCmd::RemoveDir(p));
                    continue;
                }
                queue_path(pending, p, PulseAction::Delete);
            }
        }
        EventKind::Modify(ModifyKind::Name(mode)) => match mode {
            RenameMode::From => {
                for p in ev.paths {
                    if is_known_dir(watched_dirs, &p) {
                        let _ = watch_cmd_tx.send(WatchCmd::RemoveDir(p));
                    } else {
                        queue_path(pending, p, PulseAction::Delete);
                    }
                }
            }
            RenameMode::To => {
                for p in ev.paths {
                    invalidate_if_gitignore(&p, ignore_caches);
                    if p.is_dir() {
                        if !is_fs_only_noise_path(&p) {
                            let _ = watch_cmd_tx.send(WatchCmd::AddSubtree(p));
                        }
                    } else {
                        queue_path(pending, p, PulseAction::Edit);
                    }
                }
            }
            RenameMode::Both => {
                if let Some(old) = ev.paths.first().cloned() {
                    if is_known_dir(watched_dirs, &old) {
                        let _ = watch_cmd_tx.send(WatchCmd::RemoveDir(old));
                    } else {
                        queue_path(pending, old, PulseAction::Delete);
                    }
                }
                if let Some(new) = ev.paths.get(1).cloned() {
                    invalidate_if_gitignore(&new, ignore_caches);
                    if new.is_dir() {
                        if !is_fs_only_noise_path(&new) {
                            let _ = watch_cmd_tx.send(WatchCmd::AddSubtree(new));
                        }
                    } else {
                        queue_path(pending, new, PulseAction::Edit);
                    }
                }
            }
            _ => {
                for p in ev.paths {
                    invalidate_if_gitignore(&p, ignore_caches);
                    if p.is_dir() {
                        if !is_fs_only_noise_path(&p) {
                            let _ = watch_cmd_tx.send(WatchCmd::AddSubtree(p));
                        }
                    } else if is_known_dir(watched_dirs, &p) {
                        let _ = watch_cmd_tx.send(WatchCmd::RemoveDir(p));
                    } else if p.exists() {
                        queue_path(pending, p, PulseAction::Edit);
                    } else {
                        queue_path(pending, p, PulseAction::Delete);
                    }
                }
            }
        },
        EventKind::Modify(ModifyKind::Metadata(_) | ModifyKind::Other) => {}
        EventKind::Modify(_) => {
            for p in ev.paths {
                invalidate_if_gitignore(&p, ignore_caches);
                if p.is_dir() {
                    continue;
                }
                queue_path(pending, p, PulseAction::Edit);
            }
        }
        _ => {}
    }
}

async fn flush_coalesced_batch(
    state: &Arc<AppState>,
    batch: HashMap<PathBuf, PulseAction>,
    ignore_caches: &mut HashMap<PathBuf, RepoIgnoreCache>,
) {
    let now = Instant::now();
    // Group cache-miss paths by git root so we run at most one `git check-ignore` per repo per batch
    let mut by_repo_misses: HashMap<PathBuf, Vec<String>> = HashMap::new();
    type ResolvedBatchEntry = (PathBuf, PulseAction, Option<(PathBuf, String)>);
    let mut resolved: Vec<ResolvedBatchEntry> = Vec::with_capacity(batch.len());

    for (path, action) in batch {
        if is_fs_only_noise_path(&path) {
            continue;
        }
        if let Some(root) = find_git_root(&path)
            && let Ok(rel) = path.strip_prefix(&root)
        {
            let rel_s = rel.to_string_lossy().into_owned();
            let cache = ignore_caches.entry(root.clone()).or_default();
            if cache.ancestor_ignored(&rel_s, now) || cache.get_fresh(&rel_s, now) == Some(true) {
                continue;
            }
            if cache.get_fresh(&rel_s, now).is_none() {
                by_repo_misses
                    .entry(root.clone())
                    .or_default()
                    .push(rel_s.clone());
            }
            resolved.push((path, action, Some((root, rel_s))));
        } else {
            resolved.push((path, action, None));
        }
    }

    for (root, misses) in by_repo_misses {
        let ignored_set = check_ignored_batch(&root, &misses).await;
        let cache = ignore_caches.entry(root).or_default();
        for rel in misses {
            let is_ign = ignored_set.contains(&rel);
            cache.insert(rel, is_ign, now);
        }
    }

    let mut by_repo_events: HashMap<PathBuf, Vec<(PathBuf, PulseAction)>> = HashMap::new();
    let mut loose_events: Vec<(PathBuf, PulseAction)> = Vec::new();
    for (path, action, git_key) in resolved {
        if let Some((ref root, ref rel)) = git_key
            && let Some(cache) = ignore_caches.get(root)
            && cache.get_fresh(rel, now) == Some(true)
        {
            continue;
        }
        if let Some((root, _)) = git_key {
            by_repo_events.entry(root).or_default().push((path, action));
        } else {
            loose_events.push((path, action));
        }
    }

    for (root, events) in by_repo_events {
        if events.len() > BULK_THRESHOLD {
            let paths = events.into_iter().map(|(p, _)| p).collect();
            state.record_bulk_fs_burst(&root, paths).await;
            continue;
        }
        for (path, action) in events {
            emit_fs_pulse(state, &path, action).await;
        }
    }
    for (path, action) in loose_events {
        emit_fs_pulse(state, &path, action).await;
    }
}

async fn emit_fs_pulse(state: &Arc<AppState>, path: &Path, action: PulseAction) {
    let raw = path.to_string_lossy().into_owned();
    state
        .record_file_pulse(FilePulseInput {
            raw_path: &raw,
            action,
            agent_id: None,
            agent_label: None,
            subagent_id: None,
            line_start: None,
            line_end: None,
            summary: format!("fs {:?}", action).to_lowercase(),
            from_hook: false,
        })
        .await;
}

pub async fn refresh_repo_git_stats(state: &Arc<AppState>, root: &Path) {
    let root_owned = root.to_path_buf();
    let canon_root = tokio::task::spawn_blocking(move || {
        std::fs::canonicalize(&root_owned).unwrap_or(root_owned)
    })
    .await
    .unwrap_or_else(|_| root.to_path_buf());

    let (branch, stats) = repo_branch_and_status_numstat(&canon_root).await;
    state.apply_git_stats(&canon_root, branch, stats).await;
}
