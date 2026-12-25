mod framing;
mod orbs;
#[cfg(test)]
mod tests;
mod wells;

use std::collections::HashMap;

use pulse_protocol::FileNode;

use super::chrome::{
    ChromeResolveOpts, CrestMode, CrestSizeSpec, choose_crest_mode, estimate_crest_size,
    resolve_well_chrome,
};
use super::labels::place_global_labels;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LabelTier {
    Full,
    Compact,
    HoverOnly,
}

#[derive(Clone, Debug)]
pub struct PlacedOrb {
    pub path: String,
    pub is_mutation: bool,
    pub cx: f32,
    pub cy: f32,
    pub r: f32,
    pub priority: f32,
    pub label_x: f32,
    pub label_y: f32,
    pub label_w: f32,
    pub label_h: f32,
    pub label_tier: LabelTier,
}

#[derive(Clone, Debug)]
pub struct AgentPackInput {
    pub id: String,
    pub full_w: f32,
    pub compact_w: f32,
    pub blocked: bool,
}

#[derive(Clone, Debug)]
pub struct PlacedAgentBeacon {
    pub agent_id: String,
    /// Additional agent IDs folded into this beacon pill when zoomed out (`< 85%`).
    pub extra_agent_ids: Vec<String>,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub full_w: f32,
    pub compact_w: f32,
    pub blocked: bool,
    pub compact: bool,
}

#[derive(Clone, Debug)]
pub struct PlacedSector {
    pub label: String,
    pub display: String,
    pub count: usize,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub is_sprawl: bool,
}

#[derive(Clone, Debug)]
pub struct PlacedRepoWell {
    pub root: String,
    pub repo_name: String,
    pub branch: Option<String>,
    pub bloated_count: usize,
    pub has_bulk: bool,
    pub compact: bool,
    pub crest_mode: CrestMode,
    pub cx: f32,
    pub cy: f32,
    pub radius: f32,
    pub crest_x: f32,
    pub crest_y: f32,
    pub crest_w: f32,
    pub crest_h: f32,
    pub hidden_labels: usize,
    pub orbs: Vec<PlacedOrb>,
    pub beacons: Vec<PlacedAgentBeacon>,
    pub sectors: Vec<PlacedSector>,
}

pub struct RepoPackInput<'a> {
    pub root: &'a str,
    pub repo_name: &'a str,
    pub branch: Option<&'a str>,
    pub bloated_count: usize,
    pub has_bulk: bool,
    pub mutations: &'a [&'a FileNode],
    pub reads: &'a [&'a FileNode],
    pub agents: Vec<AgentPackInput>,
}

pub(super) struct LocalSector {
    pub label: String,
    pub count: usize,
    pub angle: f32,
    pub is_sprawl: bool,
}

pub(super) struct LocalWell {
    pub root: String,
    pub repo_name: String,
    pub branch: Option<String>,
    pub bloated_count: usize,
    pub has_bulk: bool,
    pub compact: bool,
    pub radius: f32,
    pub orbs: Vec<PlacedOrb>,
    pub agents: Vec<AgentPackInput>,
    pub sectors: Vec<LocalSector>,
}

#[derive(Clone, Copy)]
pub(super) struct WellFootprint {
    pub half_w: f32,
    pub top_h: f32,
    pub bot_h: f32,
}

pub(super) fn well_footprint(w: &LocalWell, stage_w: f32) -> WellFootprint {
    let mode = choose_crest_mode(w.radius, w.compact, 1.0);
    let (cw, ch) = estimate_crest_size(CrestSizeSpec {
        repo_name: &w.repo_name,
        branch: w.branch.as_deref(),
        bloated_count: w.bloated_count,
        hidden_labels: w.orbs.len().saturating_sub(6),
        has_bulk: w.has_bulk,
        has_tidy: false,
        in_all_zone: false,
        well_radius: w.radius,
        mode,
        stage_w,
    });
    let beacon_pad_x = if w.agents.is_empty() { 0.0 } else { 26.0 };
    let beacon_pad_y = if w.agents.is_empty() { 0.0 } else { 12.0 };
    WellFootprint {
        half_w: (w.radius + beacon_pad_x).max(cw * 0.5 + 12.0),
        top_h: w.radius + ch + 16.0 + beacon_pad_y,
        bot_h: w.radius + 22.0,
    }
}

/// Deterministically packs repos into circular Gravity Wells adapted to portrait, compact laptop,
/// and wide desktop viewports, packs mass-scaled file orbs cleanly inside each membrane,
/// places agent beacons on the rim, and runs global collision-proof nameplate placement.
pub fn layout_orbital_stage(
    repos: &[RepoPackInput<'_>],
    display_names: &HashMap<String, String>,
    stage_w: f32,
    stage_h: f32,
    is_focused: bool,
    now_ms: u64,
) -> (Vec<PlacedRepoWell>, f32) {
    if repos.is_empty() {
        return (Vec::new(), stage_h);
    }

    let vertical_mode = is_vertical_stack_mode(stage_w, stage_h, repos.len());
    let max_well_r = max_well_radius(stage_w, stage_h, repos.len(), vertical_mode, is_focused);

    let local_wells: Vec<LocalWell> = repos
        .iter()
        .map(|repo| {
            orbs::pack_repo_orbs(repo, display_names, max_well_r, stage_w, is_focused, now_ms)
        })
        .collect();

    let (well_centers, prefer_vertical_scroll) =
        wells::pack_repo_wells(&local_wells, stage_w, stage_h, vertical_mode);

    let (mut placed_wells, canvas_h) = framing::auto_frame_wells(
        local_wells,
        &well_centers,
        stage_w,
        stage_h,
        is_focused,
        prefer_vertical_scroll,
    );

    let prev_hidden: Vec<bool> = placed_wells.iter().map(|w| w.hidden_labels > 0).collect();
    place_global_labels(&mut placed_wells, stage_w, canvas_h, is_focused);
    let hidden_flipped = placed_wells
        .iter()
        .zip(prev_hidden.iter())
        .any(|(w, &had)| (w.hidden_labels > 0) != had);
    if hidden_flipped {
        resolve_well_chrome(
            &mut placed_wells,
            ChromeResolveOpts {
                stage_w,
                canvas_h,
                zoom_scale: 1.0,
                cull_viewport: false,
                allow_top_crest_pin: false,
                in_all_zone: false,
                has_tidy: &[],
            },
        );
        place_global_labels(&mut placed_wells, stage_w, canvas_h, is_focused);
    }
    (placed_wells, canvas_h)
}

fn is_vertical_stack_mode(stage_w: f32, stage_h: f32, repo_count: usize) -> bool {
    if repo_count <= 1 {
        return false;
    }
    stage_h > stage_w * 1.04 || stage_w < 940.0
}

fn max_well_radius(
    stage_w: f32,
    stage_h: f32,
    repo_count: usize,
    vertical_mode: bool,
    is_focused: bool,
) -> f32 {
    if is_focused || repo_count == 1 {
        let by_w = (stage_w - 84.0) * 0.45;
        let by_h = if stage_h > stage_w {
            by_w
        } else {
            (stage_h - 92.0) * 0.46
        };
        return by_w.min(by_h).clamp(150.0, 440.0);
    }
    if vertical_mode {
        return ((stage_w - 76.0) * 0.45).clamp(140.0, 330.0);
    }
    if stage_w >= 1640.0 { 365.0 } else { 310.0 }
}
