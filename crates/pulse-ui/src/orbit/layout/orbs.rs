use std::collections::{BTreeMap, HashMap};
use std::f32::consts::{PI, TAU};

use pulse_protocol::{FileNode, PulseAction};

use super::super::labels::{estimate_nameplate_size, orb_label_priority, well_label_budget};
use super::super::metrics::{
    compute_heat, effective_bloat_tier, is_mutation_file, orb_mass_radius,
};
use super::{LabelTier, LocalSector, LocalWell, PlacedOrb, RepoPackInput};

pub(super) fn pack_repo_orbs(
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

    // Build undirected clone index pairs in `local_orbs` index space (ordered by folder)
    // so duplicated twins genuinely gravitate near each other.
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

    let est_budget = well_label_budget(max_well_r, local_orbs.len(), is_focused);
    let mut ranked_idx: Vec<usize> = (0..local_orbs.len()).collect();
    ranked_idx.sort_by(|&a, &b| local_orbs[b].priority.total_cmp(&local_orbs[a].priority));
    let mut priority_mask = vec![false; local_orbs.len()];
    for &idx in ranked_idx.iter().take(est_budget) {
        priority_mask[idx] = true;
    }

    let compact_well =
        !is_focused && (repo.mutations.len() + repo.reads.len()) <= 2 && repo.agents.is_empty();
    let rim_reserve = if rim_reads.is_empty() { 0.0 } else { 32.0 };
    let usable_core_r = (max_well_r - 26.0 - rim_reserve).max(90.0);

    let mut core_r = relax_core_orbs(
        &mut local_orbs,
        &priority_mask,
        &clone_pairs,
        orb_gap,
        usable_core_r,
        compact_well,
    );

    let read_count = rim_reads.len();
    if read_count > 0 {
        let read_orbit_r = core_r + 12.0;
        let arc_span = (PI * 0.72).min(0.46 * read_count as f32);
        let start_ang = PI * 0.5 - arc_span * 0.5;
        for (i, f) in rim_reads.iter().enumerate() {
            let ang = if read_count == 1 {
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

fn relax_core_orbs(
    local_orbs: &mut [PlacedOrb],
    priority_mask: &[bool],
    clone_pairs: &[(usize, usize)],
    orb_gap: f32,
    usable_core_r: f32,
    compact_well: bool,
) -> f32 {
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
        for &(u, v) in clone_pairs {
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
        for orb in local_orbs.iter_mut() {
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
    for orb in local_orbs.iter() {
        let edge = (orb.cx * orb.cx + orb.cy * orb.cy).sqrt() + orb.r + 16.0;
        core_r = core_r.max(edge);
    }

    if m_len > 1 {
        if core_r > usable_core_r {
            let total_orb_area: f32 = local_orbs.iter().map(|o| PI * (o.r + 4.5).powi(2)).sum();
            let usable_area = PI * (usable_core_r - 10.0).max(48.0).powi(2) * 0.64;
            let area_r_scale = if total_orb_area > usable_area {
                (usable_area / total_orb_area).sqrt().clamp(0.45, 1.0)
            } else {
                1.0
            };
            let pos_shrink = (usable_core_r / core_r).clamp(0.50, 1.0);
            let r_shrink = pos_shrink.sqrt().min(area_r_scale);
            for orb in local_orbs.iter_mut() {
                orb.cx *= pos_shrink;
                orb.cy *= pos_shrink;
                orb.r = (orb.r * r_shrink).max(if orb.is_mutation { 12.0 } else { 8.5 });
            }
        }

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
            for orb in local_orbs.iter_mut() {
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

        let (sx, sy) = local_orbs
            .iter()
            .fold((0.0, 0.0), |(ax, ay), o| (ax + o.cx, ay + o.cy));
        let mx = sx / m_len as f32;
        let my = sy / m_len as f32;
        for orb in local_orbs.iter_mut() {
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
        for orb in local_orbs.iter() {
            let edge = orb.cx.hypot(orb.cy) + orb.r + 16.0;
            core_r = core_r.max(edge);
        }
        core_r = core_r.min(usable_core_r);
    }

    core_r
}
