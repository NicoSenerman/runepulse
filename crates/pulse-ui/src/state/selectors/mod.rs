mod partition;
#[cfg(test)]
mod tests;

use pulse_protocol::{AgentInfo, FileNode, RepoInfo, TimelineEvent};

use crate::orbit::metrics::{
    BLOAT_WARN_LINES, crossed_threshold, file_ttl_ms, is_bloated_alarm, is_contested,
    is_generated_or_lockfile, is_mutation_file, is_test_source_path,
};

use super::{
    AppState, AwaySummary, HostRuntime, InspectorState, MilestoneKind, SelectedHost, StageFilter,
    is_doc_file,
};

pub use partition::{
    PartitionedRepos, QuietRepoSummary, partition_host_repos, resolve_tether_target,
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
                    && !is_test_source_path(&f.rel_path, &f.filename)
                    && !is_doc_file(&f.filename)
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
