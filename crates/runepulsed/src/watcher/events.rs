use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::Instant;

use notify::event::{CreateKind, ModifyKind, RemoveKind, RenameMode};
use notify::{Event, EventKind};
use pulse_protocol::PulseAction;
use tokio::sync::mpsc;

use crate::git::{check_ignored_batch, find_git_root};
use crate::noise::is_fs_only_noise_path;
use crate::state::{AppState, BULK_THRESHOLD, FilePulseInput};

use super::WatchCmd;
use super::ignore_cache::RepoIgnoreCache;

fn coalesce_action(prev: PulseAction, next: PulseAction) -> PulseAction {
    match (prev, next) {
        (_, PulseAction::Delete) => PulseAction::Delete,
        (PulseAction::Create, PulseAction::Edit) => PulseAction::Create,
        _ => next,
    }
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

pub(super) fn queue_synthetic_event(
    pending: &mut HashMap<PathBuf, PulseAction>,
    path: PathBuf,
    action: PulseAction,
) {
    queue_path(pending, path, action);
}

fn action_sort_rank(action: PulseAction) -> u8 {
    match action {
        PulseAction::Create => 0,
        PulseAction::Edit => 1,
        PulseAction::Delete => 2,
        _ => 3,
    }
}

pub(super) fn handle_raw_fs_event(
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
                    let _ = watch_cmd_tx.send(WatchCmd::AddSubtree {
                        path: p,
                        scan_new_files: true,
                    });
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
                        let _ = watch_cmd_tx.send(WatchCmd::AddSubtree {
                            path: p,
                            scan_new_files: true,
                        });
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
                            let _ = watch_cmd_tx.send(WatchCmd::AddSubtree {
                                path: p,
                                scan_new_files: false,
                            });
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
                            let _ = watch_cmd_tx.send(WatchCmd::AddSubtree {
                                path: new,
                                scan_new_files: false,
                            });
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
                            let _ = watch_cmd_tx.send(WatchCmd::AddSubtree {
                                path: p,
                                scan_new_files: false,
                            });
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

pub(super) async fn flush_coalesced_batch(
    state: &Arc<AppState>,
    batch: HashMap<PathBuf, PulseAction>,
    ignore_caches: &mut HashMap<PathBuf, RepoIgnoreCache>,
) {
    let now = Instant::now();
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

    for (root, mut events) in by_repo_events {
        if events.len() > BULK_THRESHOLD {
            let paths = events.into_iter().map(|(p, _)| p).collect();
            state.record_bulk_fs_burst(&root, paths).await;
            continue;
        }
        // Always flush Create before Edit/Delete so vertical splits populate sibling LOC
        // before the trimmed monolith evaluates `gutted_pct`.
        events.sort_by(|a, b| {
            action_sort_rank(a.1)
                .cmp(&action_sort_rank(b.1))
                .then_with(|| a.0.cmp(&b.0))
        });
        for (path, action) in events {
            emit_fs_pulse(state, &path, action).await;
        }
    }
    loose_events.sort_by(|a, b| {
        action_sort_rank(a.1)
            .cmp(&action_sort_rank(b.1))
            .then_with(|| a.0.cmp(&b.0))
    });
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
