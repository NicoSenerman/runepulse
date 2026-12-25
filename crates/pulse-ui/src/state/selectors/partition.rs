use std::collections::{BTreeMap, HashMap};

use pulse_protocol::{AgentInfo, AgentStatus, FileNode};

use crate::orbit::layout::{PlacedOrb, PlacedRepoWell};
use crate::orbit::metrics::{
    crossed_threshold, effective_bloat_tier, is_bloated_alarm, is_contested, is_mutation_file,
};

use super::super::{HostRuntime, StageFilter};
use super::RepoBucket;

/// Cooled peripheral 1–2 file repos untouched for longer than this dock into the bottom
/// `QUIET` tray when 5+ repos are active, preserving the full 30m TTL without crowding the stage.
pub(super) const COOLED_REPO_DOCK_MS: u64 = 5 * 60 * 1000;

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
    if let Some(dr) = a.drifted_repo.as_deref() {
        return repo_roots
            .iter()
            .find(|(root, name)| *name == dr || root.rsplit('/').next() == Some(dr))
            .map(|(root, _)| *root);
    }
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

    // Surface recent BulkPulse repos in the quiet dock even when bulk suppression kept
    // individual files out of `h.files` (e.g. clean `git merge` or massive refactor sweep).
    if allow_docking {
        for (bulk_root, &(count, ts)) in &h.bulk_notices {
            if now_ms.saturating_sub(ts) >= 20_000 {
                continue;
            }
            let already_shown = primary.iter().any(|b| b.root == bulk_root.as_str())
                || quiet_repos.iter().any(|q| q.root == bulk_root.as_str());
            if !already_shown {
                let repo_name = h
                    .repos
                    .iter()
                    .find(|r| r.root == *bulk_root)
                    .map(|r| r.name.as_str())
                    .unwrap_or_else(|| bulk_root.rsplit('/').next().unwrap_or(bulk_root));
                quiet_repos.push(QuietRepoSummary {
                    root: bulk_root.as_str(),
                    repo_name,
                    edits: count,
                    reads: 0,
                    bloated: 0,
                    max_bloated_lines: 0,
                    last_touched_ms: ts,
                });
            }
        }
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
