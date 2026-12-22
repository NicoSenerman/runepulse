use std::collections::{BTreeMap, HashMap};
use std::f32::consts::{PI, TAU};

use pulse_protocol::{FileNode, PulseAction};

use crate::format::middle_truncate;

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
pub struct PlacedAgentBeacon {
    pub agent_id: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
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
    pub mutations: &'a [&'a FileNode],
    pub reads: &'a [&'a FileNode],
    pub agents: Vec<(String, f32)>,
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
    radius: f32,
    orbs: Vec<PlacedOrb>,
    agents: Vec<(String, f32)>,
    sectors: Vec<LocalSector>,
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
        prefer_vertical_scroll,
    );

    place_global_labels(&mut placed_wells, stage_w, canvas_h, is_focused);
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

    // Identify priority orbs that should get nameplate breathing room during repulsion.
    let est_budget = well_label_budget(max_well_r, local_orbs.len(), is_focused);
    let mut ranked_idx: Vec<usize> = (0..local_orbs.len()).collect();
    ranked_idx.sort_by(|&a, &b| local_orbs[b].priority.total_cmp(&local_orbs[a].priority));
    let mut priority_mask = vec![false; local_orbs.len()];
    for &idx in ranked_idx.iter().take(est_budget) {
        priority_mask[idx] = true;
    }

    // Iterative circle + priority-corridor repulsion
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
                        orb_gap * 0.55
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
                if both_labeled {
                    let v_dist = (local_orbs[j].cy - local_orbs[i].cy).abs();
                    let need_h = (local_orbs[i].label_w + local_orbs[j].label_w) * 0.42 + 10.0;
                    let need_v = (local_orbs[i].label_h + local_orbs[j].label_h) * 0.62 + 14.0;
                    if v_dist < need_v && dx.abs() < need_h {
                        let overlap_y = need_v - v_dist;
                        let sign_y = if dy >= 0.0 { 1.0 } else { -1.0 };
                        local_orbs[i].cy -= sign_y * overlap_y * 0.22;
                        local_orbs[j].cy += sign_y * overlap_y * 0.22;
                    }
                }
            }
        }
        for orb in local_orbs.iter_mut().take(m_len) {
            orb.cx *= 0.968;
            orb.cy *= 0.968;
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

    // Enforce strict containment inside max_well_r so dense bursts never escape their membrane
    let rim_reserve = if rim_reads.is_empty() { 0.0 } else { 32.0 };
    let usable_core_r = (max_well_r - 28.0 - rim_reserve).max(90.0);
    let mut core_r: f32 = if m_len == 0 { 54.0 } else { 78.0 };
    for orb in &local_orbs {
        let edge = (orb.cx * orb.cx + orb.cy * orb.cy).sqrt() + orb.r + 18.0;
        core_r = core_r.max(edge);
    }

    if core_r > usable_core_r && m_len > 1 {
        let shrink = (usable_core_r / core_r).clamp(0.40, 1.0);
        let r_shrink = shrink.sqrt();
        for orb in &mut local_orbs {
            orb.cx *= shrink;
            orb.cy *= shrink;
            orb.r = (orb.r * r_shrink).max(if orb.is_mutation { 14.0 } else { 9.0 });
        }
        // Quick circle-only relaxation inside the clamped membrane
        for _ in 0..14 {
            for i in 0..m_len {
                for j in (i + 1)..m_len {
                    let dx = local_orbs[j].cx - local_orbs[i].cx;
                    let dy = local_orbs[j].cy - local_orbs[i].cy;
                    let dist = (dx * dx + dy * dy).sqrt().max(0.001);
                    let min_d = local_orbs[i].r + local_orbs[j].r + 6.0;
                    if dist < min_d {
                        let push = (min_d - dist) * 0.45;
                        let nx = dx / dist;
                        let ny = dy / dist;
                        local_orbs[i].cx -= nx * push;
                        local_orbs[i].cy -= ny * push;
                        local_orbs[j].cx += nx * push;
                        local_orbs[j].cy += ny * push;
                    }
                }
            }
            for orb in &mut local_orbs {
                let d = (orb.cx * orb.cx + orb.cy * orb.cy).sqrt();
                let limit = (usable_core_r - orb.r - 8.0).max(16.0);
                if d > limit {
                    let k = limit / d;
                    orb.cx *= k;
                    orb.cy *= k;
                }
            }
        }
        core_r = usable_core_r;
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
        radius: (core_r + 24.0).clamp(124.0, max_well_r),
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

    if vertical_mode {
        let gap_y = 108.0;
        let mut centers = Vec::with_capacity(n);
        let mut y = 0.0f32;
        for (i, w) in local_wells.iter().enumerate() {
            if i > 0 {
                y += local_wells[i - 1].radius + w.radius + gap_y;
            }
            let stagger = if stage_w < 780.0 {
                0.0
            } else {
                let slack = ((stage_w * 0.5) - w.radius - 42.0).clamp(0.0, 18.0);
                if i % 2 == 0 { -slack } else { slack }
            };
            centers.push((stagger, y));
        }
        return (centers, true);
    }

    let well_gap = 64.0;
    if n == 2 {
        let total_w = (local_wells[0].radius + local_wells[1].radius) * 2.0 + well_gap + 64.0;
        if total_w <= stage_w * 1.24 {
            let d = (local_wells[0].radius + local_wells[1].radius + well_gap) * 0.5;
            return (vec![(-d, -8.0), (d, 10.0)], false);
        }
        let dy = (local_wells[0].radius + local_wells[1].radius + 76.0) * 0.5;
        return (vec![(-16.0, -dy), (16.0, dy)], true);
    }

    // Landscape 3+ wells: aspect-aware spiral pack
    let aspect = (stage_w / stage_h.max(320.0)).clamp(1.15, 2.25);
    let mut centers = Vec::with_capacity(n);
    centers.push((0.0, 0.0));
    for i in 1..n {
        let ri = local_wells[i].radius;
        let mut best = (0.0f32, 0.0f32);
        let mut best_score = f32::MAX;
        for step in 0..72 {
            let ang = (step as f32 / 72.0) * TAU;
            let mut dist = local_wells[0].radius + ri + well_gap;
            for _ in 0..14 {
                let cx = ang.cos() * dist;
                let cy = ang.sin() * dist;
                let mut bumped = false;
                for j in 0..i {
                    let (ox, oy) = centers[j];
                    let need = ri + local_wells[j].radius + well_gap;
                    let cur = ((cx - ox).powi(2) + (cy - oy).powi(2)).sqrt();
                    if cur < need {
                        dist += need - cur + 2.0;
                        bumped = true;
                    }
                }
                if !bumped {
                    break;
                }
            }
            let cx = ang.cos() * dist;
            let cy = ang.sin() * dist;
            let score = (cy * aspect).powi(2) + cx.powi(2);
            if score < best_score {
                best_score = score;
                best = (cx, cy);
            }
        }
        centers.push(best);
    }

    // If the horizontal spread would compress wells too hard on a compact laptop screen,
    // reflow into a clean 2-column scrollable orbital grid.
    let (mut min_x, mut max_x) = (f32::MAX, f32::MIN);
    for (w, &(cx, _)) in local_wells.iter().zip(centers.iter()) {
        min_x = min_x.min(cx - w.radius - 28.0);
        max_x = max_x.max(cx + w.radius + 28.0);
    }
    let avail_w = (stage_w - 40.0).max(320.0);
    if (max_x - min_x) * 0.72 > avail_w {
        return (pack_two_column_grid(local_wells, avail_w), true);
    }

    (centers, false)
}

fn pack_two_column_grid(local_wells: &[LocalWell], avail_w: f32) -> Vec<(f32, f32)> {
    let col_offset = (avail_w * 0.25).clamp(180.0, 360.0);
    let mut centers = Vec::with_capacity(local_wells.len());
    let mut col_y = [0.0f32, 44.0f32];
    for w in local_wells {
        let c = if col_y[0] <= col_y[1] { 0 } else { 1 };
        let cx = if c == 0 { -col_offset } else { col_offset };
        let cy = col_y[c] + w.radius;
        centers.push((cx, cy));
        col_y[c] = cy + w.radius + 76.0;
    }
    centers
}

fn auto_frame_wells(
    local_wells: Vec<LocalWell>,
    well_centers: &[(f32, f32)],
    stage_w: f32,
    stage_h: f32,
    prefer_vertical_scroll: bool,
) -> (Vec<PlacedRepoWell>, f32) {
    let (mut min_x, mut max_x, mut min_y, mut max_y) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
    for (w, &(cx, cy)) in local_wells.iter().zip(well_centers.iter()) {
        min_x = min_x.min(cx - w.radius - 32.0);
        max_x = max_x.max(cx + w.radius + 32.0);
        min_y = min_y.min(cy - w.radius - 60.0);
        max_y = max_y.max(cy + w.radius + 40.0);
    }

    let raw_w = (max_x - min_x).max(200.0);
    let raw_h = (max_y - min_y).max(200.0);
    let avail_w = (stage_w - 36.0).max(300.0);
    let avail_h = (stage_h - 48.0).max(280.0);

    let fit_w = avail_w / raw_w;
    let fit_h = avail_h / raw_h;
    let scale = if prefer_vertical_scroll {
        fit_w.clamp(0.76, 1.06)
    } else if fit_w.min(fit_h) >= 0.72 {
        fit_w.min(fit_h).clamp(0.72, 1.12)
    } else {
        // Fit horizontally and allow smooth vertical scrolling rather than shrinking to microscopic dots
        fit_w.clamp(0.72, 1.08)
    };

    let scaled_w = raw_w * scale;
    let scaled_h = raw_h * scale;
    let canvas_h = stage_h.max(scaled_h + 56.0);
    let offset_x = (stage_w - scaled_w) * 0.5 - min_x * scale;
    let offset_y = if scaled_h + 56.0 > stage_h {
        28.0 - min_y * scale
    } else {
        (canvas_h - scaled_h) * 0.5 - min_y * scale
    };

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
                o.r = (o.r * scale).max(if o.is_mutation { 14.0 } else { 9.5 });
                o.label_x = o.cx;
                o.label_y = o.cy + o.r * 0.78;
                o
            })
            .collect();

        let (crest_x, crest_y, crest_w, crest_h) = compute_crest_rect(
            &lw.repo_name,
            lw.branch.as_deref(),
            lw.bloated_count,
            wcx,
            wcy,
            wr,
            stage_w,
        );

        let ac = lw.agents.len();
        let beacons: Vec<PlacedAgentBeacon> = lw
            .agents
            .into_iter()
            .enumerate()
            .map(|(i, (aid, raw_w))| {
                let ang = match ac {
                    1 => -PI * 0.78,
                    2 => {
                        if i == 0 {
                            -PI * 0.80
                        } else {
                            -PI * 0.20
                        }
                    }
                    _ => -PI * 0.85 + (i as f32 / (ac - 1).max(1) as f32) * (PI * 0.70),
                };
                let bw = raw_w.clamp(120.0, (stage_w - 20.0).max(120.0));
                let margin_x = (bw * 0.5 + 8.0).min(stage_w * 0.5);
                PlacedAgentBeacon {
                    agent_id: aid,
                    x: (wcx + ang.cos() * (wr + 4.0))
                        .clamp(margin_x, (stage_w - margin_x).max(margin_x)),
                    y: (wcy + ang.sin() * (wr + 4.0))
                        .clamp(crest_y + crest_h + 18.0, (canvas_h - 32.0).max(48.0)),
                    w: bw,
                }
            })
            .collect();

        let max_sec_chars = if stage_w < 680.0 { 10 } else { 14 };
        let tick_r = (wr - 14.0).max(40.0);
        let mut sectors: Vec<PlacedSector> = Vec::with_capacity(lw.sectors.len());
        let angular_nudges = [0.0f32, 0.26, -0.26, 0.52, -0.52, 0.78, -0.78];
        for sec in lw.sectors {
            let display = format!(
                "{} · {}",
                middle_truncate(&sec.label, max_sec_chars),
                sec.count
            );
            let tick_w = ((display.chars().count() as f32) * 8.6 + 20.0)
                .clamp(86.0, (stage_w - 20.0).max(86.0));
            let half_w = tick_w * 0.5 + 8.0;
            let min_y = crest_y + crest_h + 14.0;
            let max_y = (canvas_h - 16.0).max(min_y);

            let mut chosen: Option<(f32, f32)> = None;
            for &delta in &angular_nudges {
                let ang = sec.angle + delta;
                let sx = (wcx + ang.cos() * tick_r).clamp(half_w, (stage_w - half_w).max(half_w));
                let sy = (wcy + ang.sin() * tick_r).clamp(min_y, max_y);
                let hits_crest = sx - tick_w * 0.5 < crest_x + crest_w + 6.0
                    && sx + tick_w * 0.5 > crest_x - 6.0
                    && sy - 9.0 < crest_y + crest_h + 6.0
                    && sy + 9.0 > crest_y - 6.0;
                if hits_crest {
                    continue;
                }
                let hits_beacon = beacons.iter().any(|b| {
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

        placed_wells.push(PlacedRepoWell {
            root: lw.root,
            cx: wcx,
            cy: wcy,
            radius: wr,
            crest_x,
            crest_y,
            crest_w,
            crest_h,
            hidden_labels: 0,
            orbs,
            beacons,
            sectors,
        });
    }

    (placed_wells, canvas_h)
}

fn compute_crest_rect(
    repo_name: &str,
    branch: Option<&str>,
    bloated_count: usize,
    wcx: f32,
    wcy: f32,
    wr: f32,
    stage_w: f32,
) -> (f32, f32, f32, f32) {
    let show_branch = branch.is_some_and(|b| !b.is_empty()) && wr >= 165.0;
    let branch_px = if show_branch {
        branch.unwrap_or("").chars().count().min(16) as f32 * 7.2 + 18.0
    } else {
        0.0
    };
    let max_crest_w = (wr * 2.25).max(220.0).min((stage_w - 20.0).max(220.0));
    let approx_w = (repo_name.chars().count().min(22) as f32 * 9.8
        + branch_px
        + if bloated_count > 0 { 96.0 } else { 0.0 }
        + 232.0)
        .clamp(220.0, max_crest_w);
    let crest_h = 34.0;
    let crest_x = (wcx - approx_w * 0.5).clamp(10.0, (stage_w - approx_w - 10.0).max(10.0));
    let crest_y = (wcy - wr - crest_h - 8.0).max(8.0);
    (crest_x, crest_y, approx_w, crest_h)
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
                mutations: &m1,
                reads: &[],
                agents: vec![],
            },
            RepoPackInput {
                root: "/tmp/beta",
                repo_name: "beta",
                branch: Some("main"),
                bloated_count: 1,
                mutations: &m2,
                reads: &[],
                agents: vec![],
            },
            RepoPackInput {
                root: "/tmp/gamma",
                repo_name: "gamma",
                branch: Some("main"),
                bloated_count: 0,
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
    }
}
