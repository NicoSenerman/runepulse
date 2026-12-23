use std::collections::{BTreeMap, HashMap};

use pulse_protocol::{AgentInfo, AgentStatus, FileNode, RepoInfo, TimelineEvent};

use crate::orbit::layout::{PlacedOrb, PlacedRepoWell};
use crate::orbit::metrics::{
    BLOAT_WARN_LINES, crossed_threshold, effective_bloat_tier, file_ttl_ms, is_bloated_alarm,
    is_contested, is_generated_or_lockfile, is_mutation_file,
};

use super::{
    AppState, AwaySummary, HostRuntime, InspectorState, MilestoneKind, SelectedHost, StageFilter,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HostSummary {
    pub edits: usize,
    pub reads: usize,
    pub bloated: usize,
    pub active_agents: usize,
    pub blocked: usize,
}

pub struct RepoBucket<'a> {
    pub root: &'a str,
    pub repo_info: Option<&'a RepoInfo>,
    pub mutations: Vec<&'a FileNode>,
    pub reads: Vec<&'a FileNode>,
    pub agents: Vec<&'a AgentInfo>,
    pub first_seen: u64,
}

pub fn is_modal_open(s: &AppState) -> bool {
    s.help_open
        || match &s.inspector {
            Some(InspectorState::Folder(_) | InspectorState::Agent(_)) => true,
            Some(InspectorState::File(_)) => !(s.docked_split && s.can_dock_split()),
            None => false,
        }
}

pub fn current_inspected_matched_id(s: &AppState) -> Option<&str> {
    match &s.inspector {
        Some(InspectorState::File(fi)) => Some(fi.matched_id.as_str()),
        Some(InspectorState::Folder(fo)) => Some(fo.matched_id.as_str()),
        _ => None,
    }
}

pub fn is_file_dimmed(s: &AppState, host_id: &str, file: &FileNode) -> bool {
    s.hovered_agents.as_ref().is_some_and(|(hid, aids)| {
        hid != host_id
            || !aids.iter().any(|aid| {
                file.last_agent_id.as_deref() == Some(aid.as_str())
                    || file.touching_agents.iter().any(|a| a == aid)
            })
    })
}

pub fn is_file_hovered(s: &AppState, host_id: &str, path: &str) -> bool {
    s.hovered_file
        .as_ref()
        .is_some_and(|(h, p)| h == host_id && p == path)
}

/// True if a file should stay bright in Away Spotlight (`W`) mode.
pub fn is_milestone_spotlight_file(s: &AppState, host_id: &str, file: &FileNode) -> bool {
    let has_recorded = s
        .milestones
        .iter()
        .any(|m| m.host_id == host_id && m.path.as_deref() == Some(file.path.as_str()));
    has_recorded
        || crossed_threshold(file).is_some()
        || file.thrash_score >= 50
        || is_contested(file)
        || !file.clones.is_empty()
        || !file.signals.is_empty()
}

/// Summarizes architectural milestones accumulated while the user was away (>= 3m idle or spotlight active).
pub fn compute_away_summary(s: &AppState, now: u64) -> Option<AwaySummary> {
    let idle_ms = now.saturating_sub(s.last_interaction_ms);
    if !s.spotlight_away && idle_ms < 180_000 {
        return None;
    }
    if s.milestones.is_empty() {
        return None;
    }
    let mut sum = AwaySummary {
        away_mins: idle_ms / 60_000,
        ..Default::default()
    };
    for m in &s.milestones {
        match m.kind {
            MilestoneKind::SecretLeak => sum.secrets += 1,
            MilestoneKind::TestSabotage => sum.test_sabotage += 1,
            MilestoneKind::CodeGutted => sum.gutted += 1,
            MilestoneKind::SafetyEscape => sum.escapes += 1,
            MilestoneKind::ThresholdCrossed(_) => sum.crossed += 1,
            MilestoneKind::ThrashLoop => sum.thrash += 1,
            MilestoneKind::Contention => sum.contention += 1,
            MilestoneKind::CloneDetected => sum.clones += 1,
            MilestoneKind::AgentBlocked => sum.blocked += 1,
        }
    }
    (sum.total() > 0).then_some(sum)
}

/// Resolves the active/last owning `AgentInfo` for a given file on `host_id`.
pub fn file_owner_agent<'a>(s: &'a AppState, host_id: &str, path: &str) -> Option<&'a AgentInfo> {
    let idx = s.host_index(host_id)?;
    let h = &s.hosts[idx];
    let f = h.files.iter().find(|f| f.path == path)?;
    let aid = f
        .last_agent_id
        .as_deref()
        .or_else(|| f.active_mutators.last().map(String::as_str))
        .or_else(|| f.touching_agents.last().map(String::as_str))?;
    h.agents.iter().find(|a| a.id == aid)
}

pub fn filter_live_files<'a>(s: &AppState, h: &'a HostRuntime, now: u64) -> Vec<&'a FileNode> {
    h.files
        .iter()
        .filter(|f| now.saturating_sub(f.last_touched_ms) <= file_ttl_ms(f))
        .filter(|f| match s.filter {
            StageFilter::All => true,
            StageFilter::EditsOnly => is_mutation_file(f),
            StageFilter::LargeFiles => {
                !is_generated_or_lockfile(&f.filename)
                    && f.line_count.is_some_and(|n| n >= BLOAT_WARN_LINES)
            }
        })
        .collect()
}

pub fn compute_host_summary(s: &AppState, h: &HostRuntime, now: u64) -> HostSummary {
    let live = filter_live_files(s, h, now);
    let edits = live.iter().filter(|f| is_mutation_file(f)).count();
    let bloated = live.iter().filter(|f| is_bloated_alarm(f)).count();
    HostSummary {
        edits,
        reads: live.len().saturating_sub(edits),
        bloated,
        active_agents: h.active_agent_count(),
        blocked: h.blocked_or_error_count(),
    }
}

pub fn compute_stage_summary(s: &AppState, now: u64) -> HostSummary {
    match s.selected_host {
        SelectedHost::One(idx) => s
            .hosts
            .get(idx)
            .map(|h| compute_host_summary(s, h, now))
            .unwrap_or_default(),
        SelectedHost::All => s.hosts.iter().fold(HostSummary::default(), |mut acc, h| {
            let sub = compute_host_summary(s, h, now);
            acc.edits += sub.edits;
            acc.reads += sub.reads;
            acc.bloated += sub.bloated;
            acc.active_agents += sub.active_agents;
            acc.blocked += sub.blocked;
            acc
        }),
    }
}

pub fn hovered_file_node(s: &AppState) -> Option<(&str, &FileNode)> {
    let (hid, path) = s.hovered_file.as_ref()?;
    let idx = s.host_index(hid)?;
    let f = s.hosts[idx].files.iter().find(|f| &f.path == path)?;
    Some((hid.as_str(), f))
}

pub fn latest_timeline_event(s: &AppState) -> Option<(&str, &TimelineEvent)> {
    match s.selected_host {
        SelectedHost::One(idx) => s
            .hosts
            .get(idx)
            .and_then(|h| h.timeline.back().map(|ev| (h.config.label.as_str(), ev))),
        SelectedHost::All => s
            .hosts
            .iter()
            .filter_map(|h| h.timeline.back().map(|ev| (h.config.label.as_str(), ev)))
            .max_by_key(|(_, ev)| ev.ts_ms),
    }
}

/// Cooled peripheral 1–2 file repos untouched for longer than this dock into the bottom
/// `QUIET` tray when 5+ repos are active, preserving the full 30m TTL without crowding the stage.
const COOLED_REPO_DOCK_MS: u64 = 5 * 60 * 1000;

pub struct QuietRepoSummary<'a> {
    pub root: &'a str,
    pub repo_name: &'a str,
    pub edits: usize,
    pub reads: usize,
    pub bloated: usize,
    pub max_bloated_lines: u32,
    pub last_touched_ms: u64,
}

pub struct PartitionedRepos<'a> {
    pub primary: Vec<RepoBucket<'a>>,
    pub quiet_repos: Vec<QuietRepoSummary<'a>>,
    pub quiet_reads: Vec<(&'a str, &'a FileNode)>,
}

fn file_has_active_alarm(f: &FileNode) -> bool {
    !f.signals.is_empty()
        || !f.clones.is_empty()
        || is_contested(f)
        || crossed_threshold(f).is_some()
        || effective_bloat_tier(f) >= 1.5
        || f.thrash_score >= 50
}

fn resolve_agent_effective_root<'a>(
    a: &AgentInfo,
    repo_roots: &[(&'a str, &'a str)],
) -> Option<&'a str> {
    // 1. If the agent's active_path clearly lies inside one of our live repos, attach there.
    if let Some(ap) = a.active_path.as_deref() {
        let mut best: Option<&'a str> = None;
        for &(root, _) in repo_roots {
            if (ap == root
                || (ap.starts_with(root) && ap.as_bytes().get(root.len()) == Some(&b'/')))
                && best.is_none_or(|b| root.len() > b.len())
            {
                best = Some(root);
            }
        }
        if best.is_some() {
            return best;
        }
    }
    // 2. If the agent drifted into another repo by name, attach to that repo if live; otherwise
    //    return None so it surfaces cleanly in the unattached strip instead of inflating its origin cwd.
    if let Some(dr) = a.drifted_repo.as_deref() {
        return repo_roots
            .iter()
            .find(|(root, name)| *name == dr || root.rsplit('/').next() == Some(dr))
            .map(|(root, _)| *root);
    }
    // 3. Default to the agent's reported repo_root if present in live repos.
    a.repo_root.as_deref().and_then(|rr| {
        repo_roots
            .iter()
            .find(|(root, _)| *root == rr)
            .map(|(r, _)| *r)
    })
}

pub fn partition_host_repos<'a>(
    h: &'a HostRuntime,
    visible_files: &[&'a FileNode],
    focused_root: Option<&str>,
    filter: StageFilter,
    now_ms: u64,
) -> PartitionedRepos<'a> {
    let mut by_repo: BTreeMap<&'a str, Vec<&'a FileNode>> = BTreeMap::new();
    for f in visible_files {
        if let Some(fr) = focused_root
            && f.repo_root != fr
        {
            continue;
        }
        by_repo.entry(f.repo_root.as_str()).or_default().push(*f);
    }

    let repo_roots: Vec<(&'a str, &'a str)> = by_repo
        .keys()
        .map(|&root| {
            let name = h
                .repos
                .iter()
                .find(|r| r.root == root)
                .map(|r| r.name.as_str())
                .unwrap_or_else(|| root.rsplit('/').next().unwrap_or(root));
            (root, name)
        })
        .collect();

    let mut agents_by_repo: HashMap<&'a str, Vec<&'a AgentInfo>> = HashMap::new();
    for a in &h.agents {
        if !matches!(a.status, AgentStatus::Working | AgentStatus::Blocked) {
            continue;
        }
        if let Some(eff_root) = resolve_agent_effective_root(a, &repo_roots) {
            agents_by_repo.entry(eff_root).or_default().push(a);
        }
    }

    let allow_docking = focused_root.is_none() && filter == StageFilter::All;
    let mut primary: Vec<RepoBucket<'a>> = Vec::new();
    let mut quiet_reads: Vec<(&'a str, &'a FileNode)> = Vec::new();

    for (root, files) in by_repo {
        let mut mutations: Vec<&'a FileNode> = Vec::new();
        let mut reads: Vec<&'a FileNode> = Vec::new();
        let mut first_seen = u64::MAX;
        for f in files {
            first_seen = first_seen.min(f.first_seen_ms);
            if is_mutation_file(f) {
                mutations.push(f);
            } else {
                reads.push(f);
            }
        }
        mutations.sort_by(|a, b| {
            a.folder
                .cmp(&b.folder)
                .then_with(|| a.filename.cmp(&b.filename))
        });
        reads.sort_by(|a, b| {
            a.folder
                .cmp(&b.folder)
                .then_with(|| a.filename.cmp(&b.filename))
        });

        let mut repo_agents = agents_by_repo.remove(root).unwrap_or_default();
        let repo_info = h.repos.iter().find(|r| r.root == root);

        if allow_docking && mutations.is_empty() && repo_agents.is_empty() && reads.len() <= 2 {
            let rname = repo_info
                .map(|r| r.name.as_str())
                .unwrap_or_else(|| root.rsplit('/').next().unwrap_or(root));
            for f in reads {
                quiet_reads.push((rname, f));
            }
        } else {
            // Sort blocked agents first so collapsed overview pills highlight blocked attention.
            repo_agents.sort_by_key(|a| {
                if a.status == AgentStatus::Blocked {
                    0
                } else {
                    1
                }
            });
            primary.push(RepoBucket {
                root,
                repo_info,
                mutations,
                reads,
                agents: repo_agents,
                first_seen,
            });
        }
    }

    if primary.is_empty() && !quiet_reads.is_empty() {
        let mut grouped: BTreeMap<&'a str, Vec<&'a FileNode>> = BTreeMap::new();
        for (_, f) in quiet_reads.drain(..) {
            grouped.entry(f.repo_root.as_str()).or_default().push(f);
        }
        for (root, mut reads) in grouped {
            let first_seen = reads.iter().map(|f| f.first_seen_ms).min().unwrap_or(0);
            reads.sort_by(|a, b| {
                a.folder
                    .cmp(&b.folder)
                    .then_with(|| a.filename.cmp(&b.filename))
            });
            primary.push(RepoBucket {
                root,
                repo_info: h.repos.iter().find(|r| r.root == root),
                mutations: Vec::new(),
                reads,
                agents: Vec::new(),
                first_seen,
            });
        }
    }

    let sort_primary = |buckets: &mut Vec<RepoBucket<'a>>| {
        buckets.sort_by(|a, b| {
            (!a.mutations.is_empty())
                .cmp(&!b.mutations.is_empty())
                .reverse()
                .then_with(|| b.mutations.len().cmp(&a.mutations.len()))
                .then_with(|| a.first_seen.cmp(&b.first_seen))
                .then_with(|| a.root.cmp(b.root))
        });
    };
    sort_primary(&mut primary);

    // When 5+ repos are live on the stage (unfiltered), gracefully dock cooled peripheral
    // 1–2 file repos (untouched > 5m, no active agents, no critical alarms/800L+ monoliths)
    // into the bottom `QUIET` strip while keeping at least 4 wells on stage (no 4→3 cliff).
    let mut quiet_repos: Vec<QuietRepoSummary<'a>> = Vec::new();
    if allow_docking && primary.len() >= 5 {
        let mut kept: Vec<RepoBucket<'a>> = Vec::with_capacity(primary.len());
        let mut candidates_to_dock: Vec<RepoBucket<'a>> = Vec::new();
        for bucket in primary {
            let total_files = bucket.mutations.len() + bucket.reads.len();
            let last_touched = bucket
                .mutations
                .iter()
                .chain(bucket.reads.iter())
                .map(|f| f.last_touched_ms)
                .max()
                .unwrap_or(0);
            let is_cool = now_ms.saturating_sub(last_touched) > COOLED_REPO_DOCK_MS;
            let has_alarm = bucket
                .mutations
                .iter()
                .chain(bucket.reads.iter())
                .any(|f| file_has_active_alarm(f));
            let peripheral = total_files <= 2 && bucket.agents.is_empty() && is_cool && !has_alarm;
            if peripheral {
                candidates_to_dock.push(bucket);
            } else {
                kept.push(bucket);
            }
        }
        candidates_to_dock.sort_by_key(|b| {
            std::cmp::Reverse(
                b.mutations
                    .iter()
                    .chain(b.reads.iter())
                    .map(|f| f.last_touched_ms)
                    .max()
                    .unwrap_or(0),
            )
        });
        let mut dock_iter = candidates_to_dock.into_iter();
        while kept.len() < 4 {
            if let Some(b) = dock_iter.next() {
                kept.push(b);
            } else {
                break;
            }
        }
        sort_primary(&mut kept);
        for b in dock_iter {
            let repo_name = b
                .repo_info
                .map(|r| r.name.as_str())
                .unwrap_or_else(|| b.root.rsplit('/').next().unwrap_or(b.root));
            let mut bloated = 0usize;
            let mut max_bloated_lines = 0u32;
            for f in b.mutations.iter().chain(b.reads.iter()) {
                if is_bloated_alarm(f) {
                    bloated += 1;
                    max_bloated_lines = max_bloated_lines.max(f.line_count.unwrap_or(0));
                }
            }
            let last_touched_ms = b
                .mutations
                .iter()
                .chain(b.reads.iter())
                .map(|f| f.last_touched_ms)
                .max()
                .unwrap_or(0);
            quiet_repos.push(QuietRepoSummary {
                root: b.root,
                repo_name,
                edits: b.mutations.len(),
                reads: b.reads.len(),
                bloated,
                max_bloated_lines,
                last_touched_ms,
            });
        }
        primary = kept;
    }

    PartitionedRepos {
        primary,
        quiet_repos,
        quiet_reads,
    }
}

pub fn resolve_tether_target<'a>(
    agent: &AgentInfo,
    well: &'a PlacedRepoWell,
    bucket: &RepoBucket<'_>,
    file_by_path: &HashMap<&str, &FileNode>,
) -> Option<&'a PlacedOrb> {
    agent
        .active_path
        .as_deref()
        .and_then(|ap| well.orbs.iter().find(|o| o.path == ap))
        .or_else(|| {
            well.orbs
                .iter()
                .filter(|o| {
                    file_by_path.get(o.path.as_str()).is_some_and(|f| {
                        f.last_agent_id.as_deref() == Some(agent.id.as_str())
                            || f.touching_agents.iter().any(|x| x == &agent.id)
                    })
                })
                .max_by_key(|o| {
                    file_by_path
                        .get(o.path.as_str())
                        .map_or(0, |f| f.last_touched_ms)
                })
        })
        .or_else(|| {
            if bucket.mutations.len() == 1 {
                well.orbs.first()
            } else {
                None
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::HostConfig;
    use pulse_protocol::PulseAction;

    fn make_file(repo: &str, name: &str, action: PulseAction, touched_ms: u64) -> FileNode {
        let root = format!("/tmp/{repo}");
        FileNode {
            path: format!("{root}/src/{name}"),
            repo_root: root,
            rel_path: format!("src/{name}"),
            folder: "src".into(),
            filename: name.into(),
            last_action: action,
            last_agent_id: None,
            last_agent_label: None,
            touching_agents: vec![],
            git_status: if action.is_mutation() {
                Some("M".into())
            } else {
                None
            },
            lines_added: if action.is_mutation() { 10 } else { 0 },
            lines_removed: 0,
            redacted: false,
            deleted: false,
            first_seen_ms: touched_ms,
            last_touched_ms: touched_ms,
            last_mutated_ms: action.is_mutation().then_some(touched_ms),
            touch_count: 1,
            last_line: None,
            line_count: Some(180),
            baseline_line_count: Some(170),
            recent_mutations_3m: 0,
            thrash_score: 0,
            active_mutators: vec![],
            clones: vec![],
            signals: Default::default(),
        }
    }

    #[test]
    fn cooled_peripheral_repos_dock_and_drifted_agents_follow_target_repo() {
        let now = 1_000_000u64;
        let cool_ts = now - COOLED_REPO_DOCK_MS - 60_000;
        let hot_ts = now - 15_000;

        let mut host = HostRuntime::new(HostConfig {
            id: "local".into(),
            label: "LOCAL".into(),
            url: "ws://127.0.0.1:0".into(),
            zed_ssh: None,
            bearer_token: None,
            bearer_token_env: None,
        });

        // 2 large hot repos + 1 alarmed cooled repo + 3 quiet cooled 1-file repos + 1 read-only repo
        for i in 0..4 {
            host.files.push(make_file(
                "hot-alpha",
                &format!("a{i}.rs"),
                PulseAction::Edit,
                hot_ts,
            ));
            host.files.push(make_file(
                "hot-beta",
                &format!("b{i}.rs"),
                PulseAction::Edit,
                hot_ts,
            ));
        }
        let mut alarmed = make_file("alarmed-repo", "keys.rs", PulseAction::Edit, cool_ts);
        alarmed.signals.secret_leak_line = Some(12);
        host.files.push(alarmed);

        host.files
            .push(make_file("quiet-one", "q1.rs", PulseAction::Edit, cool_ts));
        host.files
            .push(make_file("quiet-two", "q2.rs", PulseAction::Edit, cool_ts));
        host.files.push(make_file(
            "quiet-three",
            "q3.rs",
            PulseAction::Edit,
            cool_ts,
        ));
        host.files
            .push(make_file("dotfiles", "cfg.md", PulseAction::Read, hot_ts));

        // Agent whose cwd is `dotfiles` but drifted into `hot-beta`
        host.agents.push(AgentInfo {
            id: "ag-drift".into(),
            terminal_id: None,
            pane_id: None,
            session_id: None,
            harness: "pi".into(),
            label: "worker-1".into(),
            workspace: None,
            repo_root: Some("/tmp/dotfiles".into()),
            status: AgentStatus::Working,
            blocked_reason: None,
            active_tool: None,
            active_path: None,
            active_since_ms: None,
            last_exit_code: None,
            output_tail: None,
            subagents: vec![],
            updated_at_ms: hot_ts,
            fg_pid: None,
            bash_error_streak: 0,
            mutated_folders: 1,
            drifted_repo: Some("hot-beta".into()),
        });

        let visible: Vec<&FileNode> = host.files.iter().collect();
        let part = partition_host_repos(&host, &visible, None, StageFilter::All, now);

        // `hot-alpha`, `hot-beta`, `alarmed-repo` + 1 freshest quiet repo stay primary (min 4 wells);
        // the 2 older cooled quiet repos dock; `dotfiles` docks to `quiet_reads` because the
        // drifted agent followed `hot-beta`!
        let primary_roots: Vec<&str> = part.primary.iter().map(|b| b.root).collect();
        assert!(primary_roots.contains(&"/tmp/hot-alpha"));
        assert!(primary_roots.contains(&"/tmp/hot-beta"));
        assert!(primary_roots.contains(&"/tmp/alarmed-repo"));
        assert!(!primary_roots.contains(&"/tmp/dotfiles"));
        assert_eq!(part.primary.len(), 4);
        assert_eq!(part.quiet_repos.len(), 2);
        assert_eq!(part.quiet_reads.len(), 1);

        let beta = part
            .primary
            .iter()
            .find(|b| b.root == "/tmp/hot-beta")
            .unwrap();
        assert_eq!(beta.agents.len(), 1);
        assert_eq!(beta.agents[0].id, "ag-drift");

        // Under StageFilter::LargeFiles, docking must be disabled so filtered repos never hide.
        let filtered = partition_host_repos(&host, &visible, None, StageFilter::LargeFiles, now);
        assert!(filtered.quiet_repos.is_empty());
        assert!(filtered.quiet_reads.is_empty());
    }
}
