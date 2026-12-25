use std::collections::HashSet;
use std::path::{Path, PathBuf};

use pulse_protocol::{AgentInfo, CloneLink, FileNode, LineTouch, PulseAction, StreamEvent};

use crate::noise::is_baseline_skipped_path;
use crate::security::{count_str_lines, probe_safe_file_lines, read_safe_file};

use super::super::InnerState;
use super::super::clones::{FileFingerprint, build_fingerprint};
use super::super::signals::{ContentProbe, analyze_content, is_test_path};
use super::{
    AGENT_FOLDER_WINDOW_MS, BULK_THRESHOLD, BULK_WINDOW_MS, CLONE_READ_CAP_BYTES,
    CONTENTION_WINDOW_MS, MAX_MUTATION_TIMESTAMPS, THRASH_WINDOW_MS,
};

pub(super) struct DiskProbeInput {
    pub valid_probe: PathBuf,
    pub fname_probe: String,
    pub rel_probe: String,
    pub action: PulseAction,
    pub redacted: bool,
    pub from_hook: bool,
    pub want_fp: bool,
    pub session_baseline_str: Option<String>,
}

pub(super) struct DiskProbeResult {
    pub missing: bool,
    pub is_binary: bool,
    pub line_count: Option<u32>,
    pub fingerprint: Option<FileFingerprint>,
    pub content_probe: Option<ContentProbe>,
}

pub(super) async fn probe_file_on_disk(input: DiskProbeInput) -> DiskProbeResult {
    let DiskProbeInput {
        valid_probe,
        fname_probe,
        rel_probe,
        action,
        redacted,
        from_hook,
        want_fp,
        session_baseline_str,
    } = input;
    tokio::task::spawn_blocking(move || {
        let missing = !valid_probe.exists();
        if missing || redacted || (from_hook && action == PulseAction::Delete) {
            return DiskProbeResult {
                missing,
                is_binary: false,
                line_count: None,
                fingerprint: None,
                content_probe: None,
            };
        }
        if want_fp && let Ok(rf) = read_safe_file(&valid_probe, CLONE_READ_CAP_BYTES) {
            if rf.binary {
                return DiskProbeResult {
                    missing: false,
                    is_binary: true,
                    line_count: None,
                    fingerprint: None,
                    content_probe: None,
                };
            }
            if let Some(content) = rf.content {
                let lc = Some(count_str_lines(&content));
                let fp = build_fingerprint(fname_probe, is_test_path(&rel_probe), &content);
                let probe = analyze_content(&rel_probe, &content, session_baseline_str.as_deref());
                return DiskProbeResult {
                    missing: false,
                    is_binary: false,
                    line_count: lc,
                    fingerprint: Some(fp),
                    content_probe: Some(probe),
                };
            }
        }
        let (lc, is_binary) = probe_safe_file_lines(&valid_probe);
        DiskProbeResult {
            missing: false,
            is_binary,
            line_count: lc,
            fingerprint: None,
            content_probe: None,
        }
    })
    .await
    .unwrap_or(DiskProbeResult {
        missing: false,
        is_binary: false,
        line_count: None,
        fingerprint: None,
        content_probe: None,
    })
}

pub(super) fn update_agent_folder_drift(
    inner: &mut InnerState,
    agent_id: Option<&str>,
    action: PulseAction,
    repo_root: &str,
    folder: &str,
    ts: u64,
) -> Option<AgentInfo> {
    let aid = agent_id?;
    if action.is_mutation() {
        let folders = inner.agent_folders.entry(aid.to_string()).or_default();
        folders.insert(format!("{repo_root}/{folder}"), ts);
        folders.retain(|_, t| ts.saturating_sub(*t) <= AGENT_FOLDER_WINDOW_MS);
        let folder_cnt = folders.len() as u16;
        if let Some(agent) = inner.agents.get_mut(aid) {
            if agent.repo_root.is_none() {
                agent.repo_root = Some(repo_root.to_string());
            }
            let mut dirty = false;
            if agent.mutated_folders != folder_cnt {
                agent.mutated_folders = folder_cnt;
                dirty = true;
            }
            if let Some(ref home_repo) = agent.repo_root
                && home_repo != repo_root
            {
                let rname = repo_root
                    .rsplit('/')
                    .next()
                    .unwrap_or(repo_root)
                    .to_string();
                if agent.drifted_repo.as_deref() != Some(rname.as_str()) {
                    agent.drifted_repo = Some(rname);
                    dirty = true;
                }
            }
            if dirty {
                let mut wire = agent.clone();
                wire.output_tail = None;
                return Some(wire);
            }
        }
    } else if let Some(agent) = inner.agents.get_mut(aid)
        && agent.repo_root.is_none()
    {
        agent.repo_root = Some(repo_root.to_string());
    }
    None
}

pub(super) fn update_bulk_window(
    inner: &mut InnerState,
    repo_root: &str,
    rel_path: &str,
    seq: u64,
    ts: u64,
) -> (bool, Option<StreamEvent>) {
    let repo_name = inner
        .repos
        .get(repo_root)
        .map(|r| r.name.clone())
        .unwrap_or_else(|| repo_root.to_string());
    let w = inner.bulk_windows.entry(repo_root.to_string()).or_default();
    if ts.saturating_sub(w.window_start_ms) > BULK_WINDOW_MS {
        w.window_start_ms = ts;
        w.paths.clear();
        w.emitted = false;
    }
    w.paths.insert(rel_path.to_string());
    if w.paths.len() > BULK_THRESHOLD {
        let bulk = if !w.emitted || w.paths.len().is_multiple_of(10) {
            w.emitted = true;
            Some(StreamEvent::BulkPulse {
                seq,
                ts_ms: ts,
                repo_root: repo_root.to_string(),
                repo_name,
                file_count: w.paths.len(),
                sample_paths: w.paths.iter().take(5).cloned().collect(),
            })
        } else {
            None
        };
        (true, bulk)
    } else {
        (false, None)
    }
}

pub(super) fn update_mutation_windows(
    inner: &mut InnerState,
    path_str: &str,
    action: PulseAction,
    agent_id: Option<&str>,
    ts: u64,
    back_attributed: bool,
) -> (u16, Vec<String>) {
    let times = inner
        .mutation_times
        .entry(path_str.to_string())
        .or_default();
    while times
        .front()
        .is_some_and(|t| ts.saturating_sub(*t) > THRASH_WINDOW_MS)
    {
        times.pop_front();
    }
    if action.is_mutation() {
        if back_attributed && let Some(last) = times.back_mut() {
            *last = ts;
        } else {
            times.push_back(ts);
            while times.len() > MAX_MUTATION_TIMESTAMPS {
                times.pop_front();
            }
        }
    }
    let recent_muts = times.len() as u16;

    let mutators = inner
        .mutating_agents
        .entry(path_str.to_string())
        .or_default();
    mutators.retain(|_, last_ts| ts.saturating_sub(*last_ts) <= CONTENTION_WINDOW_MS);
    if action.is_mutation()
        && let Some(aid) = agent_id
    {
        mutators.insert(aid.to_string(), ts);
    }
    let mut active_mutators: Vec<String> = mutators.keys().cloned().collect();
    active_mutators.sort();
    (recent_muts, active_mutators)
}

pub(in crate::state) fn compute_thrash_score(
    recent_mutations_3m: u16,
    touches: &[LineTouch],
    bash_error_streak: u16,
    now: u64,
) -> u8 {
    let mut score: u32 = match recent_mutations_3m {
        0..=2 => 0,
        3 => 30,
        4 => 45,
        5..=6 => 62,
        _ => 78,
    };

    // Line-locality concentration: >= 3 mutation touches within ±30 lines inside 3m
    let recent_lines: Vec<u32> = touches
        .iter()
        .filter(|t| t.action.is_mutation() && now.saturating_sub(t.ts_ms) <= THRASH_WINDOW_MS)
        .map(|t| t.line_start)
        .collect();
    if recent_lines.len() >= 3 {
        let concentrated = recent_lines.iter().any(|&anchor| {
            recent_lines
                .iter()
                .filter(|&&l| anchor.abs_diff(l) <= 30)
                .count()
                >= 3
        });
        if concentrated {
            score += 24;
        }
    }

    if recent_mutations_3m >= 2 && bash_error_streak > 0 {
        score += u32::from(bash_error_streak.min(3)) * 15;
    }

    score.min(100) as u8
}

pub(super) fn apply_clone_fingerprint(
    inner: &mut InnerState,
    repo_root: &str,
    path_str: &str,
    deleted: bool,
    fingerprint: Option<FileFingerprint>,
) -> (Option<Vec<CloneLink>>, Vec<FileNode>) {
    let mut changed_peers: Vec<FileNode> = Vec::new();
    if deleted {
        inner.clone_index.remove_file(repo_root, path_str);
        for peer in inner.files.values_mut() {
            let before = peer.clones.len();
            peer.clones.retain(|c| c.peer_path != path_str);
            if peer.clones.len() != before {
                changed_peers.push(peer.clone());
            }
        }
        return (Some(Vec::new()), changed_peers);
    }
    let Some(fp) = fingerprint else {
        return (None, changed_peers);
    };
    let (links, reverse) = inner.clone_index.upsert_and_match(repo_root, path_str, fp);
    let new_peer_set: HashSet<&str> = reverse.iter().map(|(p, _)| p.as_str()).collect();

    // Purge stale reverse-links on peers that no longer match `path_str`.
    for peer in inner.files.values_mut() {
        if peer.repo_root == repo_root
            && peer.path != path_str
            && !new_peer_set.contains(peer.path.as_str())
        {
            let before = peer.clones.len();
            peer.clones.retain(|c| c.peer_path != path_str);
            if peer.clones.len() != before {
                changed_peers.push(peer.clone());
            }
        }
    }

    for (peer_path, rev_link) in reverse {
        if let Some(peer) = inner.files.get_mut(&peer_path) {
            let prev = peer.clones.clone();
            if let Some(existing) = peer
                .clones
                .iter_mut()
                .find(|c| c.peer_path == rev_link.peer_path)
            {
                *existing = rev_link;
            } else {
                peer.clones.push(rev_link);
            }
            peer.clones.sort_by(|a, b| {
                b.shared_lines
                    .cmp(&a.shared_lines)
                    .then_with(|| b.is_stem_twin.cmp(&a.is_stem_twin))
                    .then_with(|| a.peer_path.cmp(&b.peer_path))
            });
            peer.clones.truncate(2);
            if peer.clones != prev {
                changed_peers.push(peer.clone());
            }
        }
    }
    (Some(links), changed_peers)
}

pub(super) fn other_repo_lines_added(
    inner: &InnerState,
    repo_root: &str,
    exclude_path: &str,
) -> i64 {
    inner
        .files
        .values()
        .filter(|f| {
            f.repo_root == repo_root
                && f.path != exclude_path
                && !f.deleted
                && !is_baseline_skipped_path(Path::new(&f.path))
        })
        .map(|f| {
            let Some(base) = f.baseline_line_count else {
                return 0;
            };
            let cur = f.line_count.unwrap_or(base);
            (i64::from(cur) - i64::from(base)).max(0)
        })
        .sum()
}

pub(super) fn compute_repo_compensation(
    inner: &mut InnerState,
    repo_root: &str,
    path_str: &str,
    content_probe: Option<&ContentProbe>,
    ts: u64,
) -> (i64, i32) {
    if let Some(p) = content_probe
        && p.test_assert_delta > 0
    {
        let repo_tests = inner
            .test_assert_deltas
            .entry(repo_root.to_string())
            .or_default();
        repo_tests.insert(path_str.to_string(), (p.test_assert_delta, ts));
        repo_tests.retain(|_, (_, t)| ts.saturating_sub(*t) <= CONTENTION_WINDOW_MS);
    }
    let other_repo_lines_added = other_repo_lines_added(inner, repo_root, path_str);
    let other_repo_test_asserts_gained: i32 = inner
        .test_assert_deltas
        .get(repo_root)
        .map(|m| {
            m.iter()
                .filter(|(p, (_, t))| {
                    p.as_str() != path_str && ts.saturating_sub(*t) <= CONTENTION_WINDOW_MS
                })
                .map(|(_, (d, _))| (*d).max(0))
                .sum()
        })
        .unwrap_or(0);
    (other_repo_lines_added, other_repo_test_asserts_gained)
}
