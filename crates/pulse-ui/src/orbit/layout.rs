use std::collections::{BTreeMap, HashMap};
use std::f32::consts::{PI, TAU};

use pulse_protocol::{FileNode, PulseAction};

use crate::format::middle_truncate;

use super::chrome::{CrestMode, choose_crest_mode, estimate_crest_size, resolve_well_chrome};
use super::labels::{
    estimate_nameplate_size, orb_label_priority, place_global_labels, well_label_budget,
};
use super::metrics::{compute_heat, effective_bloat_tier, is_mutation_file, orb_mass_radius};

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

struct LocalSector {
    label: String,
    count: usize,
    angle: f32,
    is_sprawl: bool,
}

struct LocalWell {
    root: String,
    repo_name: String,
    branch: Option<String>,
    bloated_count: usize,
    has_bulk: bool,
    compact: bool,
    radius: f32,
    orbs: Vec<PlacedOrb>,
    agents: Vec<AgentPackInput>,
    sectors: Vec<LocalSector>,
}

#[derive(Clone, Copy)]
struct WellFootprint {
    half_w: f32,
    top_h: f32,
    bot_h: f32,
}

fn well_footprint(w: &LocalWell, stage_w: f32) -> WellFootprint {
    let mode = choose_crest_mode(w.radius, w.compact, 1.0);
    let (cw, ch) = estimate_crest_size(
        &w.repo_name,
        w.branch.as_deref(),
        w.bloated_count,
        w.orbs.len().saturating_sub(6),
        w.has_bulk,
        false,
        false,
        w.radius,
        mode,
        stage_w,
    );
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
        .map(|repo| pack_repo_orbs(repo, display_names, max_well_r, stage_w, is_focused, now_ms))
        .collect();

    let (well_centers, prefer_vertical_scroll) =
        pack_repo_wells(&local_wells, stage_w, stage_h, vertical_mode);

    let (mut placed_wells, canvas_h) = auto_frame_wells(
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
            stage_w,
            canvas_h,
            1.0,
            false,
            false,
            false,
            &[],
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

fn pack_repo_orbs(
    repo: &RepoPackInput<'_>,
    display_names: &HashMap<String, String>,
    max_well_r: f32,
    stage_w: f32,
    is_focused: bool,
    now_ms: u64,
) -> LocalWell {
    let reads_only_repo = repo.mutations.is_empty() && !repo.reads.is_empty();
    let core_files: &[&FileNode] = if reads_only_repo {
        repo.reads
    } else {
        repo.mutations
    };
    let rim_reads: &[&FileNode] = if reads_only_repo { &[] } else { repo.reads };

    let count = core_files.len();
    let (orb_scale, orb_gap) = if count > 24 {
        (0.64, 10.0)
    } else if count > 14 {
        (0.74, 14.0)
    } else if count >= 8 {
        (0.86, 26.0)
    } else {
        (1.0, 44.0)
    };

    let mut by_folder: BTreeMap<&str, Vec<&FileNode>> = BTreeMap::new();
    for f in core_files {
        by_folder.entry(f.folder.as_str()).or_default().push(*f);
    }
    let folder_count = by_folder.len().max(1);
    let mut local_orbs: Vec<PlacedOrb> = Vec::new();
    let mut core_idx = 0usize;

    for (f_idx, (_, group)) in by_folder.iter().enumerate() {
        let sector_base = -PI * 0.5 + (f_idx as f32 / folder_count as f32) * TAU;
        let sector_span = TAU / (folder_count as f32);
        for (in_idx, f) in group.iter().enumerate() {
            let is_mut = is_mutation_file(f);
            let r = orb_mass_radius(f) * orb_scale * if is_mut { 1.0 } else { 0.86 };
            let (cx, cy) = if count == 1 {
                (0.0, 0.0)
            } else {
                let frac = (in_idx as f32 + 0.5) / (group.len() as f32).max(1.0);
                let ang =
                    sector_base + (frac - 0.5) * sector_span * 0.78 + (core_idx as f32) * 0.14;
                let ring_step = if count > 16 { 24.0 } else { 36.0 };
                let ring_dist = if core_idx == 0 && count >= 4 {
                    18.0
                } else {
                    44.0 + ring_step * (core_idx as f32).sqrt()
                };
                (ang.cos() * ring_dist, ang.sin() * ring_dist)
            };
            let label = display_names
                .get(&f.path)
                .map(String::as_str)
                .unwrap_or(&f.filename);
            let hm = compute_heat(f, now_ms);
            let tier = if !is_mut || (count >= 6 && hm.heat < 0.62 && effective_bloat_tier(f) < 1.5)
            {
                LabelTier::Compact
            } else {
                LabelTier::Full
            };
            let (lw, lh) = estimate_nameplate_size(f, label, tier, is_mut, stage_w);
            let priority = orb_label_priority(f, is_mut, now_ms);
            local_orbs.push(PlacedOrb {
                path: f.path.clone(),
                is_mutation: is_mut,
                cx,
                cy,
                r,
                priority,
                label_x: cx,
                label_y: cy + r * 0.78,
                label_w: lw,
                label_h: lh,
                label_tier: tier,
            });
            core_idx += 1;
        }
    }

    // Build undirected clone index pairs in `local_orbs` index space (which is ordered by folder,
    // NOT `core_files` order) so duplicated twins genuinely gravitate near each other.
    let path_to_idx: HashMap<&str, usize> = local_orbs
        .iter()
        .enumerate()
        .map(|(i, o)| (o.path.as_str(), i))
        .collect();
    let mut clone_pairs: Vec<(usize, usize)> = Vec::new();
    for f in core_files {
        let Some(&u) = path_to_idx.get(f.path.as_str()) else {
            continue;
        };
        for link in &f.clones {
            if let Some(&v) = path_to_idx.get(link.peer_path.as_str())
                && u != v
            {
                let pair = (u.min(v), u.max(v));
                if !clone_pairs.contains(&pair) {
                    clone_pairs.push(pair);
                }
            }
        }
    }

    // Identify priority orbs that should get nameplate breathing room during repulsion.
    let est_budget = well_label_budget(max_well_r, local_orbs.len(), is_focused);
    let mut ranked_idx: Vec<usize> = (0..local_orbs.len()).collect();
    ranked_idx.sort_by(|&a, &b| local_orbs[b].priority.total_cmp(&local_orbs[a].priority));
    let mut priority_mask = vec![false; local_orbs.len()];
    for &idx in ranked_idx.iter().take(est_budget) {
        priority_mask[idx] = true;
    }

    // Compute usable membrane core budget BEFORE repulsion so dense 20–40 file repos never
    // tower vertically and then get crushed into an overlapping central lump.
    let compact_well =
        !is_focused && (repo.mutations.len() + repo.reads.len()) <= 2 && repo.agents.is_empty();
    let rim_reserve = if rim_reads.is_empty() { 0.0 } else { 32.0 };
    let usable_core_r = (max_well_r - 26.0 - rim_reserve).max(90.0);

    // Iterative isotropic circle packing + gentle 2D nameplate spread + clone affinity
    let m_len = local_orbs.len();
    for _ in 0..42 {
        for i in 0..m_len {
            for j in (i + 1)..m_len {
                let dx = local_orbs[j].cx - local_orbs[i].cx;
                let dy = local_orbs[j].cy - local_orbs[i].cy;
                let dist = (dx * dx + dy * dy).sqrt().max(0.001);
                let both_labeled = priority_mask[i] && priority_mask[j];
                let min_d = local_orbs[i].r
                    + local_orbs[j].r
                    + if both_labeled {
                        orb_gap
                    } else {
                        orb_gap * 0.65
                    };
                if dist < min_d {
                    let push = (min_d - dist) * 0.52;
                    let nx = dx / dist;
                    let ny = dy / dist;
                    local_orbs[i].cx -= nx * push;
                    local_orbs[i].cy -= ny * push;
                    local_orbs[j].cx += nx * push;
                    local_orbs[j].cy += ny * push;
                }
                if both_labeled && m_len <= 18 {
                    // Spread labeled orbs in BOTH X and Y so dense repos stay circular instead
                    // of stretching into a skinny vertical tower.
                    let v_dist = dy.abs();
                    let need_h = (local_orbs[i].label_w + local_orbs[j].label_w) * 0.36 + 8.0;
                    let need_v = (local_orbs[i].label_h + local_orbs[j].label_h) * 0.56 + 12.0;
                    if v_dist < need_v && dx.abs() < need_h {
                        let overlap_y = need_v - v_dist;
                        let sign_y = if dy >= 0.0 { 1.0 } else { -1.0 };
                        let sign_x = if dx >= 0.0 { 1.0 } else { -1.0 };
                        local_orbs[i].cy -= sign_y * overlap_y * 0.14;
                        local_orbs[j].cy += sign_y * overlap_y * 0.14;
                        local_orbs[i].cx -= sign_x * overlap_y * 0.12;
                        local_orbs[j].cx += sign_x * overlap_y * 0.12;
                    }
                }
            }
        }
        // Gently pull clone-bonded twins into the same neighborhood while preserving separation.
        for &(u, v) in &clone_pairs {
            let dx = local_orbs[v].cx - local_orbs[u].cx;
            let dy = local_orbs[v].cy - local_orbs[u].cy;
            let dist = dx.hypot(dy).max(0.001);
            let target = local_orbs[u].r + local_orbs[v].r + 56.0;
            if dist > target {
                let pull = ((dist - target) * 0.045).min(6.0);
                let nx = dx / dist;
                let ny = dy / dist;
                local_orbs[u].cx += nx * pull;
                local_orbs[u].cy += ny * pull;
                local_orbs[v].cx -= nx * pull;
                local_orbs[v].cy -= ny * pull;
            }
        }
        for orb in local_orbs.iter_mut().take(m_len) {
            orb.cx *= 0.976;
            orb.cy *= 0.976;
            // Soft radial ceiling during initial packing prevents single outliers from blowing up `core_r`.
            let d = orb.cx.hypot(orb.cy);
            let soft_lim = (usable_core_r * 1.18 - orb.r).max(40.0);
            if d > soft_lim {
                let k = soft_lim / d;
                orb.cx *= k;
                orb.cy *= k;
            }
        }
    }

    if m_len > 0 {
        let (sum_x, sum_y) = local_orbs
            .iter()
            .fold((0.0, 0.0), |(sx, sy), o| (sx + o.cx, sy + o.cy));
        let mx = sum_x / m_len as f32;
        let my = sum_y / m_len as f32;
        for orb in &mut local_orbs {
            orb.cx -= mx;
            orb.cy -= my;
        }
    }

    let mut core_r: f32 = if m_len == 0 {
        48.0
    } else if compact_well {
        52.0
    } else {
        78.0
    };
    for orb in &local_orbs {
        let edge = (orb.cx * orb.cx + orb.cy * orb.cy).sqrt() + orb.r + 16.0;
        core_r = core_r.max(edge);
    }

    if m_len > 1 {
        if core_r > usable_core_r {
            // Compute exact area-safe orb radius shrink so 25–45 orbs fit cleanly without overlapping.
            let total_orb_area: f32 = local_orbs.iter().map(|o| PI * (o.r + 4.5).powi(2)).sum();
            let usable_area = PI * (usable_core_r - 10.0).max(48.0).powi(2) * 0.64;
            let area_r_scale = if total_orb_area > usable_area {
                (usable_area / total_orb_area).sqrt().clamp(0.45, 1.0)
            } else {
                1.0
            };
            let pos_shrink = (usable_core_r / core_r).clamp(0.50, 1.0);
            let r_shrink = pos_shrink.sqrt().min(area_r_scale);
            for orb in &mut local_orbs {
                orb.cx *= pos_shrink;
                orb.cy *= pos_shrink;
                orb.r = (orb.r * r_shrink).max(if orb.is_mutation { 12.0 } else { 8.5 });
            }
        }

        // Full non-overlapping circle-packing relaxation inside `usable_core_r` so dense wells
        // distribute evenly across the full disc instead of clumping in the middle.
        let min_pad = if m_len > 24 {
            8.0
        } else if m_len > 14 {
            10.0
        } else {
            12.0
        };
        let relax_iters = if core_r > usable_core_r || m_len > 12 {
            48
        } else {
            18
        };
        for _ in 0..relax_iters {
            let mut any_overlap = false;
            for i in 0..m_len {
                for j in (i + 1)..m_len {
                    let dx = local_orbs[j].cx - local_orbs[i].cx;
                    let dy = local_orbs[j].cy - local_orbs[i].cy;
                    let dist = dx.hypot(dy);
                    let min_d = local_orbs[i].r + local_orbs[j].r + min_pad;
                    if dist < min_d {
                        any_overlap = true;
                        let (nx, ny) = if dist > 0.01 {
                            (dx / dist, dy / dist)
                        } else {
                            let ang = ((i * 11 + j * 17) as f32) * 0.91;
                            (ang.cos(), ang.sin())
                        };
                        let push = (min_d - dist) * 0.52;
                        local_orbs[i].cx -= nx * push;
                        local_orbs[i].cy -= ny * push;
                        local_orbs[j].cx += nx * push;
                        local_orbs[j].cy += ny * push;
                    }
                }
            }
            for orb in &mut local_orbs {
                let d = orb.cx.hypot(orb.cy);
                let limit = (usable_core_r - orb.r - 10.0).max(16.0);
                if d > limit {
                    let k = limit / d;
                    orb.cx *= k;
                    orb.cy *= k;
                }
            }
            if !any_overlap {
                break;
            }
        }

        // Re-center, re-clamp inside `usable_core_r`, and compute true outermost core radius.
        let (sx, sy) = local_orbs
            .iter()
            .fold((0.0, 0.0), |(ax, ay), o| (ax + o.cx, ay + o.cy));
        let mx = sx / m_len as f32;
        let my = sy / m_len as f32;
        for orb in &mut local_orbs {
            orb.cx -= mx;
            orb.cy -= my;
            let d = orb.cx.hypot(orb.cy);
            let limit = (usable_core_r - orb.r - 10.0).max(16.0);
            if d > limit {
                let k = limit / d;
                orb.cx *= k;
                orb.cy *= k;
            }
        }
        core_r = if compact_well { 52.0 } else { 78.0 };
        for orb in &local_orbs {
            let edge = orb.cx.hypot(orb.cy) + orb.r + 16.0;
            core_r = core_r.max(edge);
        }
        core_r = core_r.min(usable_core_r);
    }

    let read_count = rim_reads.len();
    if read_count > 0 {
        let read_orbit_r = core_r + 12.0;
        let arc_span = (PI * 0.72).min(0.46 * read_count as f32);
        let start_ang = PI * 0.5 - arc_span * 0.5;
        for (i, f) in rim_reads.iter().enumerate() {
            let ang = if read_count == 1 {
                // Place lone rim read at ~4 o'clock so it never hangs straight down into
                // the next stacked repo's crest on portrait monitors.
                PI * 0.34
            } else {
                start_ang + (i as f32 / (read_count - 1) as f32) * arc_span
            };
            let cx = ang.cos() * read_orbit_r;
            let cy = ang.sin() * read_orbit_r;
            let label = display_names
                .get(&f.path)
                .map(String::as_str)
                .unwrap_or(&f.filename);
            let (lw, lh) = estimate_nameplate_size(f, label, LabelTier::Compact, false, stage_w);
            let priority = orb_label_priority(f, false, now_ms);
            local_orbs.push(PlacedOrb {
                path: f.path.clone(),
                is_mutation: false,
                cx,
                cy,
                r: 13.0,
                priority,
                label_x: cx,
                label_y: cy + 18.0,
                label_w: lw,
                label_h: lh,
                label_tier: LabelTier::Compact,
            });
        }
        core_r = core_r.max(read_orbit_r + 22.0);
    }

    let mut local_sectors = Vec::new();
    if count >= 8 && folder_count >= 3 {
        for (f_idx, (folder_name, group)) in by_folder.iter().enumerate() {
            if folder_name.is_empty() || group.len() < 2 {
                continue;
            }
            let ang = -PI * 0.5 + (f_idx as f32 / folder_count as f32) * TAU;
            let short = folder_name.rsplit('/').next().unwrap_or(folder_name);
            let created_count = group
                .iter()
                .filter(|f| f.last_action == PulseAction::Create)
                .count();
            local_sectors.push(LocalSector {
                label: short.to_string(),
                count: group.len(),
                angle: ang,
                is_sprawl: created_count >= 5 || group.len() >= 10,
            });
        }
    }

    LocalWell {
        root: repo.root.to_string(),
        repo_name: repo.repo_name.to_string(),
        branch: repo.branch.map(ToString::to_string),
        bloated_count: repo.bloated_count,
        has_bulk: repo.has_bulk,
        compact: compact_well,
        radius: if compact_well {
            (core_r + 22.0).clamp(84.0, max_well_r)
        } else {
            (core_r + 24.0).clamp(124.0, max_well_r)
        },
        orbs: local_orbs,
        agents: repo.agents.clone(),
        sectors: local_sectors,
    }
}

fn pack_repo_wells(
    local_wells: &[LocalWell],
    stage_w: f32,
    stage_h: f32,
    vertical_mode: bool,
) -> (Vec<(f32, f32)>, bool) {
    let n = local_wells.len();
    if n == 1 {
        return (vec![(0.0, 0.0)], false);
    }

    let fps: Vec<WellFootprint> = local_wells
        .iter()
        .map(|w| well_footprint(w, stage_w))
        .collect();

    if vertical_mode {
        let mut centers = Vec::with_capacity(n);
        let mut y = 0.0f32;
        for (i, (w, fp)) in local_wells.iter().zip(fps.iter()).enumerate() {
            if i > 0 {
                y += fps[i - 1].bot_h + fp.top_h + 26.0;
            }
            let stagger = if stage_w < 780.0 {
                0.0
            } else {
                let slack = ((stage_w * 0.5) - fp.half_w - 22.0).clamp(0.0, 18.0);
                if i % 2 == 0 { -slack } else { slack }
            };
            let _ = w;
            centers.push((stagger, y));
        }
        return (centers, true);
    }

    let avail_w = (stage_w - 40.0).max(320.0);
    if n == 2 {
        let gap_x = 34.0;
        let total_w = (fps[0].half_w + fps[1].half_w) * 2.0 + gap_x + 32.0;
        if total_w <= stage_w * 1.18 {
            let d = (fps[0].half_w + fps[1].half_w + gap_x) * 0.5;
            return (vec![(-d, -8.0), (d, 10.0)], false);
        }
        let dy = (fps[0].bot_h + fps[1].top_h + 34.0) * 0.5;
        return (vec![(-16.0, -dy), (16.0, dy)], true);
    }

    // For 6+ active repos in landscape, pack directly into a balanced multi-column widescreen
    // constellation so the entire monitor width is utilized with zero crest/beacon pileups.
    if n >= 6 {
        return (pack_widescreen_masonry(local_wells, &fps, avail_w), true);
    }

    // Landscape 3–5 wells: footprint-aware widescreen elliptical pack (clears both membranes
    // and repo crest/beacon halos, biased horizontally across 16:9 screens).
    let aspect = (stage_w / stage_h.max(320.0)).clamp(1.25, 2.35);
    let mut centers = Vec::with_capacity(n);
    centers.push((0.0, 0.0));
    for i in 1..n {
        let ri = local_wells[i].radius;
        let fpi = fps[i];
        let mut best = (0.0f32, 0.0f32);
        let mut best_score = f32::MAX;
        for step in 0..72 {
            let ang = (step as f32 / 72.0) * TAU;
            let ca = ang.cos();
            let sa = ang.sin();
            let mut dist = local_wells[0].radius + ri + 52.0;
            for _ in 0..28 {
                let cx = ca * dist;
                let cy = sa * dist;
                let mut bumped = false;
                for j in 0..i {
                    let (ox, oy) = centers[j];
                    let fpj = fps[j];
                    let dx = cx - ox;
                    let dy = cy - oy;
                    // Circle clearance
                    let need_r = ri + local_wells[j].radius + 44.0;
                    let cur = dx.hypot(dy);
                    if cur < need_r {
                        dist += need_r - cur + 2.0;
                        bumped = true;
                        continue;
                    }
                    // Asymmetric footprint box clearance with directional ray-exit step
                    let min_x_sep = fpi.half_w + fpj.half_w + 14.0;
                    let overlap_y = if cy >= oy {
                        (oy + fpj.bot_h + 14.0) - (cy - fpi.top_h)
                    } else {
                        (cy + fpi.bot_h + 14.0) - (oy - fpj.top_h)
                    };
                    let overlap_x = min_x_sep - dx.abs();
                    if overlap_x > 0.0 && overlap_y > 0.0 {
                        let tx = if ca.abs() > 0.12 && dx * ca >= -1.0 {
                            overlap_x / ca.abs()
                        } else {
                            f32::MAX
                        };
                        let ty = if sa.abs() > 0.12 && dy * sa >= -1.0 {
                            overlap_y / sa.abs()
                        } else {
                            f32::MAX
                        };
                        let step_out = tx.min(ty).min(overlap_x.max(overlap_y)) + 6.0;
                        dist += step_out;
                        bumped = true;
                    }
                }
                if !bumped {
                    break;
                }
            }
            let cx = ca * dist;
            let cy = sa * dist;
            let score = (cy * aspect * 1.15).powi(2) + cx.powi(2);
            if score < best_score {
                best_score = score;
                best = (cx, cy);
            }
        }
        centers.push(best);
    }

    // If horizontal spread would compress wells below 80%, reflow into widescreen masonry lanes.
    let (mut min_x, mut max_x) = (f32::MAX, f32::MIN);
    for (fp, &(cx, _)) in fps.iter().zip(centers.iter()) {
        min_x = min_x.min(cx - fp.half_w);
        max_x = max_x.max(cx + fp.half_w);
    }
    if (max_x - min_x) * 0.80 > avail_w {
        return (pack_widescreen_masonry(local_wells, &fps, avail_w), true);
    }

    (centers, false)
}

/// Distributes 4–12+ wells across 2–5 balanced orbital lanes spanning the full widescreen width,
/// sizing each column from its true widest well footprint so large + small wells never overlap,
/// and staggering lanes center-first so the hottest repo claims visual prominence.
fn pack_widescreen_masonry(
    local_wells: &[LocalWell],
    fps: &[WellFootprint],
    avail_w: f32,
) -> Vec<(f32, f32)> {
    let n = local_wells.len();
    let max_cols = if avail_w >= 2100.0 {
        5
    } else if avail_w >= 1660.0 {
        4
    } else if avail_w >= 1120.0 {
        3
    } else {
        2
    };
    let avg_w = (fps.iter().map(|fp| fp.half_w * 2.0).sum::<f32>() / (n.max(1) as f32)).max(220.0);
    let mut cols = ((avail_w / (avg_w + 22.0)).floor() as usize)
        .clamp(2, max_cols)
        .min(n.max(1));

    const LANE_GAP: f32 = 24.0;
    loop {
        let base_staggers: &[f32] = match cols {
            2 => &[0.0, 32.0],
            3 => &[24.0, 0.0, 18.0],
            4 => &[28.0, 0.0, 14.0, 42.0],
            _ => &[34.0, 12.0, 0.0, 16.0, 40.0],
        };
        let mut col_y: Vec<f32> = (0..cols)
            .map(|c| base_staggers[c % base_staggers.len()])
            .collect();
        let mut col_max_hw = vec![0.0_f32; cols];
        let mut assigned: Vec<(usize, f32, usize)> = Vec::with_capacity(n);
        let mut col_counts = vec![0usize; cols];

        for fp in fps {
            let mut best_c = 0usize;
            let mut best_y = f32::MAX;
            for (c, &cy_base) in col_y.iter().enumerate() {
                let cy_est = cy_base + fp.top_h;
                if cy_est < best_y - 0.5 {
                    best_y = cy_est;
                    best_c = c;
                }
            }
            let cy = col_y[best_c] + fp.top_h;
            let row_idx = col_counts[best_c];
            assigned.push((best_c, cy, row_idx));
            col_max_hw[best_c] = col_max_hw[best_c].max(fp.half_w);
            col_y[best_c] = cy + fp.bot_h + 24.0;
            col_counts[best_c] += 1;
        }

        let needed_w: f32 = col_max_hw.iter().map(|&hw| hw * 2.0).sum::<f32>()
            + LANE_GAP * (cols.saturating_sub(1) as f32);
        // If actual column widths would compress too tightly, step down column count cleanly.
        if cols > 2 && needed_w * 0.76 > avail_w {
            cols -= 1;
            continue;
        }

        // Distribute leftover horizontal breathing room without creating desert gaps on ultrawide.
        let extra_per_gap = if cols > 1 && avail_w > needed_w {
            ((avail_w - needed_w) / (cols as f32)).min(88.0)
        } else {
            0.0
        };
        let eff_gap = LANE_GAP + extra_per_gap;
        let total_w = col_max_hw.iter().map(|&hw| hw * 2.0).sum::<f32>()
            + eff_gap * (cols.saturating_sub(1) as f32);

        let mut lane_cx = vec![0.0_f32; cols];
        let mut cursor_x = -total_w * 0.5;
        for c in 0..cols {
            lane_cx[c] = cursor_x + col_max_hw[c];
            cursor_x += col_max_hw[c] * 2.0 + eff_gap;
        }

        return assigned
            .into_iter()
            .zip(fps.iter())
            .map(|((c, cy, row_idx), fp)| {
                let slack = (col_max_hw[c] - fp.half_w).clamp(0.0, 20.0);
                let jitter_x = if (row_idx + c).is_multiple_of(2) {
                    -slack * 0.42
                } else {
                    slack * 0.42
                };
                (lane_cx[c] + jitter_x, cy)
            })
            .collect();
    }
}

fn auto_frame_wells(
    local_wells: Vec<LocalWell>,
    well_centers: &[(f32, f32)],
    stage_w: f32,
    stage_h: f32,
    is_focused: bool,
    prefer_vertical_scroll: bool,
) -> (Vec<PlacedRepoWell>, f32) {
    let fps: Vec<WellFootprint> = local_wells
        .iter()
        .map(|w| well_footprint(w, stage_w))
        .collect();

    let (mut min_x, mut max_x, mut min_y, mut max_y) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
    for (fp, &(cx, cy)) in fps.iter().zip(well_centers.iter()) {
        min_x = min_x.min(cx - fp.half_w);
        max_x = max_x.max(cx + fp.half_w);
        min_y = min_y.min(cy - fp.top_h);
        max_y = max_y.max(cy + fp.bot_h);
    }

    let raw_w = (max_x - min_x).max(200.0);
    let raw_h = (max_y - min_y).max(200.0);
    let avail_w = (stage_w - 32.0).max(300.0);
    let avail_h = (stage_h - 44.0).max(280.0);

    let fit_w = avail_w / raw_w;
    let fit_h = avail_h / raw_h;
    let scale = if prefer_vertical_scroll {
        fit_w.clamp(0.65, 1.04)
    } else if fit_w.min(fit_h) >= 0.78 {
        fit_w.min(fit_h).clamp(0.78, 1.12)
    } else {
        // Fit horizontally across the full widescreen and allow smooth vertical scrolling
        fit_w.clamp(0.65, 1.06)
    };

    let scaled_w = raw_w * scale;
    let scaled_h = raw_h * scale;
    let canvas_h = stage_h.max(scaled_h + 48.0);
    let offset_x = (stage_w - scaled_w) * 0.5 - min_x * scale;
    let offset_y = if scaled_h + 48.0 > stage_h {
        24.0 - min_y * scale
    } else {
        (canvas_h - scaled_h) * 0.5 - min_y * scale
    };

    let mut pending_sectors: Vec<Vec<LocalSector>> = Vec::with_capacity(local_wells.len());
    let mut placed_wells = Vec::with_capacity(local_wells.len());
    for (lw, &(lcx, lcy)) in local_wells.into_iter().zip(well_centers.iter()) {
        let wcx = lcx * scale + offset_x;
        let wcy = lcy * scale + offset_y;
        let wr = lw.radius * scale;

        let orbs: Vec<PlacedOrb> = lw
            .orbs
            .into_iter()
            .map(|mut o| {
                o.cx = wcx + o.cx * scale;
                o.cy = wcy + o.cy * scale;
                o.r = (o.r * scale).max(if o.is_mutation {
                    (12.0 * scale).max(9.5)
                } else {
                    (8.5 * scale).max(7.5)
                });
                o.label_x = o.cx;
                o.label_y = o.cy + o.r * 0.78;
                o
            })
            .collect();

        let est_budget = well_label_budget(wr, orbs.len(), is_focused);
        let est_hidden = orbs.len().saturating_sub(est_budget);
        let mode = choose_crest_mode(wr, lw.compact, 1.0);
        let (crest_w, crest_h) = estimate_crest_size(
            &lw.repo_name,
            lw.branch.as_deref(),
            lw.bloated_count,
            est_hidden,
            lw.has_bulk,
            false,
            false,
            wr,
            mode,
            stage_w,
        );
        let crest_x = (wcx - crest_w * 0.5).clamp(10.0, (stage_w - crest_w - 10.0).max(10.0));
        let crest_y = (wcy - wr - crest_h - 8.0).max(8.0);

        let beacons: Vec<PlacedAgentBeacon> = lw
            .agents
            .into_iter()
            .map(|ag| {
                let fw = ag.full_w.clamp(120.0, (stage_w - 20.0).max(120.0));
                let cw = ag.compact_w.clamp(98.0, (stage_w - 20.0).max(98.0));
                PlacedAgentBeacon {
                    agent_id: ag.id,
                    extra_agent_ids: Vec::new(),
                    x: wcx,
                    y: wcy,
                    w: fw,
                    full_w: fw,
                    compact_w: cw,
                    blocked: ag.blocked,
                    compact: false,
                }
            })
            .collect();

        pending_sectors.push(lw.sectors);
        placed_wells.push(PlacedRepoWell {
            root: lw.root,
            repo_name: lw.repo_name,
            branch: lw.branch,
            bloated_count: lw.bloated_count,
            has_bulk: lw.has_bulk,
            compact: lw.compact,
            crest_mode: mode,
            cx: wcx,
            cy: wcy,
            radius: wr,
            crest_x,
            crest_y,
            crest_w,
            crest_h,
            hidden_labels: est_hidden,
            orbs,
            beacons,
            sectors: Vec::new(),
        });
    }

    // Globally resolve all repo crests and orbiting agent beacons before placing sector ticks.
    resolve_well_chrome(
        &mut placed_wells,
        stage_w,
        canvas_h,
        1.0,
        false,
        false,
        false,
        &[],
    );

    let max_sec_chars = if stage_w < 680.0 { 10 } else { 14 };
    let angular_nudges = [0.0f32, 0.26, -0.26, 0.52, -0.52, 0.78, -0.78];
    for (well, raw_sectors) in placed_wells.iter_mut().zip(pending_sectors) {
        let tick_r = (well.radius - 14.0).max(40.0);
        let min_y = if well.crest_y < well.cy {
            well.crest_y + well.crest_h + 14.0
        } else {
            16.0
        };
        let max_y = (canvas_h - 16.0).max(min_y);
        let mut sectors: Vec<PlacedSector> = Vec::with_capacity(raw_sectors.len());
        for sec in raw_sectors {
            let display = format!(
                "{} · {}",
                middle_truncate(&sec.label, max_sec_chars),
                sec.count
            );
            let tick_w = ((display.chars().count() as f32) * 8.6 + 20.0)
                .clamp(86.0, (stage_w - 20.0).max(86.0));
            let half_w = tick_w * 0.5 + 8.0;

            let mut chosen: Option<(f32, f32)> = None;
            for &delta in &angular_nudges {
                let ang = sec.angle + delta;
                let sx =
                    (well.cx + ang.cos() * tick_r).clamp(half_w, (stage_w - half_w).max(half_w));
                let sy = (well.cy + ang.sin() * tick_r).clamp(min_y, max_y);
                let hits_crest = sx - tick_w * 0.5 < well.crest_x + well.crest_w + 6.0
                    && sx + tick_w * 0.5 > well.crest_x - 6.0
                    && sy - 9.0 < well.crest_y + well.crest_h + 6.0
                    && sy + 9.0 > well.crest_y - 6.0;
                if hits_crest {
                    continue;
                }
                let hits_beacon = well.beacons.iter().any(|b| {
                    sx - tick_w * 0.5 < b.x + b.w * 0.5 + 8.0
                        && sx + tick_w * 0.5 > b.x - b.w * 0.5 - 8.0
                        && sy - 9.0 < b.y + 18.0
                        && sy + 9.0 > b.y - 18.0
                });
                if hits_beacon {
                    continue;
                }
                let hits_sector = sectors.iter().any(|s| {
                    sx - tick_w * 0.5 < s.x + s.w * 0.5 + 14.0
                        && sx + tick_w * 0.5 > s.x - s.w * 0.5 - 14.0
                        && sy - 9.0 < s.y + 14.0
                        && sy + 9.0 > s.y - 14.0
                });
                if !hits_sector {
                    chosen = Some((sx, sy));
                    break;
                }
            }
            if let Some((sx, sy)) = chosen {
                sectors.push(PlacedSector {
                    label: sec.label,
                    display,
                    count: sec.count,
                    x: sx,
                    y: sy,
                    w: tick_w,
                    is_sprawl: sec.is_sprawl,
                });
            }
        }
        well.sectors = sectors;
    }

    (placed_wells, canvas_h)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pulse_protocol::PulseAction;

    fn dummy_file(repo: &str, idx: usize, lines: u32) -> FileNode {
        let root = format!("/tmp/{repo}");
        let name = format!("module_{idx}.rs");
        FileNode {
            path: format!("{root}/src/{name}"),
            repo_root: root,
            rel_path: format!("src/{name}"),
            folder: "src".into(),
            filename: name,
            last_action: PulseAction::Edit,
            last_agent_id: None,
            last_agent_label: None,
            touching_agents: vec![],
            git_status: Some("M".into()),
            lines_added: 12,
            lines_removed: 3,
            redacted: false,
            deleted: false,
            first_seen_ms: 1000,
            last_touched_ms: 10_000 - (idx as u64 * 100),
            last_mutated_ms: Some(10_000 - (idx as u64 * 100)),
            touch_count: if idx < 3 { 5 } else { 1 },
            last_line: None,
            line_count: Some(lines),
            baseline_line_count: Some(lines.saturating_sub(20)),
            recent_mutations_3m: if idx < 3 { 4 } else { 1 },
            thrash_score: if idx == 2 { 65 } else { 0 },
            active_mutators: vec![],
            clones: vec![],
            signals: Default::default(),
        }
    }

    #[test]
    fn portrait_stacks_three_repos_vertically_without_clipping() {
        let f1 = [dummy_file("alpha", 1, 520), dummy_file("alpha", 2, 180)];
        let f2 = [dummy_file("beta", 1, 900), dummy_file("beta", 2, 220)];
        let f3 = [dummy_file("gamma", 1, 140)];
        let m1: Vec<&FileNode> = f1.iter().collect();
        let m2: Vec<&FileNode> = f2.iter().collect();
        let m3: Vec<&FileNode> = f3.iter().collect();
        let inputs = vec![
            RepoPackInput {
                root: "/tmp/alpha",
                repo_name: "alpha",
                branch: Some("main"),
                bloated_count: 1,
                has_bulk: false,
                mutations: &m1,
                reads: &[],
                agents: vec![],
            },
            RepoPackInput {
                root: "/tmp/beta",
                repo_name: "beta",
                branch: Some("main"),
                bloated_count: 1,
                has_bulk: false,
                mutations: &m2,
                reads: &[],
                agents: vec![],
            },
            RepoPackInput {
                root: "/tmp/gamma",
                repo_name: "gamma",
                branch: Some("main"),
                bloated_count: 0,
                has_bulk: false,
                mutations: &m3,
                reads: &[],
                agents: vec![],
            },
        ];
        let names = HashMap::new();
        let (wells, _h) = layout_orbital_stage(&inputs, &names, 900.0, 1500.0, false, 12_000);
        assert_eq!(wells.len(), 3);
        assert!(wells[1].cy > wells[0].cy + wells[0].radius);
        assert!(wells[2].cy > wells[1].cy + wells[1].radius);
        for w in &wells {
            assert!(
                w.cx - w.radius >= 0.0,
                "well clipped left: {}",
                w.cx - w.radius
            );
            assert!(
                w.cx + w.radius <= 900.0,
                "well clipped right: {}",
                w.cx + w.radius
            );
        }
    }

    #[test]
    fn dense_burst_has_zero_overlapping_persistent_labels_and_keeps_monoliths() {
        let mut files = Vec::new();
        for i in 0..32 {
            let lc = if i == 0 {
                1500
            } else if i == 1 {
                920
            } else if i < 5 {
                460
            } else {
                120
            };
            files.push(dummy_file("runepulse", i, lc));
        }
        let muts: Vec<&FileNode> = files.iter().collect();
        let inputs = vec![RepoPackInput {
            root: "/tmp/runepulse",
            repo_name: "runepulse",
            branch: Some("main"),
            bloated_count: 5,
            has_bulk: false,
            mutations: &muts,
            reads: &[],
            agents: vec![],
        }];
        let names = HashMap::new();
        let (wells, _) = layout_orbital_stage(&inputs, &names, 900.0, 1500.0, false, 12_000);
        let w = &wells[0];
        let visible: Vec<&PlacedOrb> = w
            .orbs
            .iter()
            .filter(|o| o.label_tier != LabelTier::HoverOnly)
            .collect();
        assert!(visible.len() >= 6 && visible.len() <= 14);
        assert!(w.hidden_labels > 0);
        // Monolith (idx 0, 1500L) must be persistently labeled
        assert!(visible.iter().any(|o| o.path.ends_with("module_0.rs")));
        // Zero overlap between any two persistent labels
        for i in 0..visible.len() {
            for j in (i + 1)..visible.len() {
                let a = visible[i];
                let b = visible[j];
                let overlap_x = (a.label_x - b.label_x).abs() < (a.label_w + b.label_w) * 0.5;
                let overlap_y = (a.label_y - b.label_y).abs() < (a.label_h + b.label_h) * 0.5;
                assert!(
                    !(overlap_x && overlap_y),
                    "overlapping labels: {} vs {}",
                    a.path,
                    b.path
                );
            }
        }

        // Dense 32-file well must have zero orb-vs-orb overlaps and fill both axes evenly.
        for i in 0..w.orbs.len() {
            for j in (i + 1)..w.orbs.len() {
                let a = &w.orbs[i];
                let b = &w.orbs[j];
                let dist = (a.cx - b.cx).hypot(a.cy - b.cy);
                assert!(
                    dist >= a.r + b.r - 1.5,
                    "overlapping orbs in dense 32-file well: {} vs {} (dist={dist:.1}, sum_r={:.1})",
                    a.path,
                    b.path,
                    a.r + b.r
                );
            }
        }
        let min_ox = w.orbs.iter().map(|o| o.cx - o.r).fold(f32::MAX, f32::min);
        let max_ox = w.orbs.iter().map(|o| o.cx + o.r).fold(f32::MIN, f32::max);
        let min_oy = w.orbs.iter().map(|o| o.cy - o.r).fold(f32::MAX, f32::min);
        let max_oy = w.orbs.iter().map(|o| o.cy + o.r).fold(f32::MIN, f32::max);
        let aspect = (max_ox - min_ox) / (max_oy - min_oy).max(1.0);
        assert!(
            (0.62..=1.60).contains(&aspect),
            "expected balanced circular packing in dense well, got aspect={aspect:.2}"
        );
    }

    #[test]
    fn ten_repos_on_widescreen_use_full_width_with_zero_crest_or_beacon_overlaps() {
        let mut owned: Vec<(String, Vec<FileNode>)> = Vec::new();
        for r in 0..10 {
            let name = format!("repo-service-{r}");
            let count = if r < 2 { 10 } else { 2 };
            let files: Vec<FileNode> = (0..count)
                .map(|i| dummy_file(&name, i, if i == 0 { 900 } else { 220 }))
                .collect();
            owned.push((name, files));
        }
        let mut_slices: Vec<Vec<&FileNode>> =
            owned.iter().map(|(_, fs)| fs.iter().collect()).collect();
        let inputs: Vec<RepoPackInput<'_>> = owned
            .iter()
            .enumerate()
            .map(|(r, (name, _))| RepoPackInput {
                root: &mut_slices[r][0].repo_root,
                repo_name: name.as_str(),
                branch: Some("main"),
                bloated_count: 1,
                has_bulk: false,
                mutations: &mut_slices[r],
                reads: &[],
                agents: if r < 3 {
                    vec![
                        AgentPackInput {
                            id: format!("ag-{r}-a"),
                            full_w: 190.0,
                            compact_w: 120.0,
                            blocked: r == 0,
                        },
                        AgentPackInput {
                            id: format!("ag-{r}-b"),
                            full_w: 175.0,
                            compact_w: 118.0,
                            blocked: false,
                        },
                    ]
                } else {
                    vec![]
                },
            })
            .collect();

        let names = HashMap::new();
        let stage_w = 1920.0;
        let stage_h = 960.0;
        let (mut wells, canvas_h) =
            layout_orbital_stage(&inputs, &names, stage_w, stage_h, false, 12_000);
        assert_eq!(wells.len(), 10);

        // Widescreen width utilization: wells must span > 68% of the 1920px monitor.
        let min_x = wells
            .iter()
            .map(|w| w.cx - w.radius)
            .fold(f32::MAX, f32::min);
        let max_x = wells
            .iter()
            .map(|w| w.cx + w.radius)
            .fold(f32::MIN, f32::max);
        assert!(
            (max_x - min_x) > stage_w * 0.68,
            "expected widescreen spread, got {:.1}px of {:.1}px",
            max_x - min_x,
            stage_w
        );

        // Zero well-vs-well membrane overlap at 100% zoom.
        for i in 0..wells.len() {
            for j in (i + 1)..wells.len() {
                let a = &wells[i];
                let b = &wells[j];
                let dist = (a.cx - b.cx).hypot(a.cy - b.cy);
                assert!(
                    dist >= a.radius + b.radius - 1.0,
                    "overlapping membranes: {} vs {} (dist={:.1}, sum_r={:.1})",
                    a.repo_name,
                    b.repo_name,
                    dist,
                    a.radius + b.radius
                );
            }
        }

        // Zero crest-vs-crest overlap at 100% zoom.
        for i in 0..wells.len() {
            for j in (i + 1)..wells.len() {
                let a = &wells[i];
                let b = &wells[j];
                let ox = a.crest_x < b.crest_x + b.crest_w && a.crest_x + a.crest_w > b.crest_x;
                let oy = a.crest_y < b.crest_y + b.crest_h && a.crest_y + a.crest_h > b.crest_y;
                assert!(
                    !(ox && oy),
                    "overlapping crests at 100%: {} vs {}",
                    a.repo_name,
                    b.repo_name
                );
            }
        }

        // Simulate 70% overview zoom and verify crests simplify, multi-beacons fold, and zero overlap.
        for w in &mut wells {
            w.cx = (w.cx - stage_w * 0.5) * 0.70 + stage_w * 0.5;
            w.cy = (w.cy - stage_h * 0.5) * 0.70 + stage_h * 0.5;
            w.radius *= 0.70;
        }
        resolve_well_chrome(&mut wells, stage_w, canvas_h, 0.70, true, false, false, &[]);

        assert!(wells.iter().all(|w| w.crest_mode == CrestMode::Overview));
        assert_eq!(wells[0].beacons.len(), 1);
        assert_eq!(wells[0].beacons[0].extra_agent_ids.len(), 1);
        assert!(wells[0].beacons[0].w >= 150.0);
        for i in 0..wells.len() {
            for j in (i + 1)..wells.len() {
                let a = &wells[i];
                let b = &wells[j];
                let ox = a.crest_x < b.crest_x + b.crest_w && a.crest_x + a.crest_w > b.crest_x;
                let oy = a.crest_y < b.crest_y + b.crest_h && a.crest_y + a.crest_h > b.crest_y;
                assert!(
                    !(ox && oy),
                    "overlapping crests at 70%: {} vs {}",
                    a.repo_name,
                    b.repo_name
                );
            }
        }
    }
}
