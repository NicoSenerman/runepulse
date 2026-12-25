use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use pulse_protocol::{AgentInfo, AgentStatus, FileNode};

use crate::orbit::camera::OrbitCamera;
use crate::orbit::labels::estimate_nameplate_size;
use crate::orbit::layout::{LabelTier, PlacedRepoWell, RepoPackInput, layout_orbital_stage};
use crate::state::{OrbDragState, OrbPlacement};

pub(super) fn cached_orbital_layout(
    host_id: &str,
    pack_inputs: &[RepoPackInput<'_>],
    display_names: &HashMap<String, String>,
    stage_w: f32,
    canvas_avail_h: f32,
    focused_root: Option<&str>,
    now_ms: u64,
) -> (Vec<PlacedRepoWell>, f32) {
    let mut hasher = DefaultHasher::new();
    host_id.hash(&mut hasher);
    (stage_w.round() as i32).hash(&mut hasher);
    (canvas_avail_h.round() as i32).hash(&mut hasher);
    focused_root.hash(&mut hasher);
    pack_inputs.len().hash(&mut hasher);
    for r in pack_inputs {
        r.root.hash(&mut hasher);
        r.repo_name.hash(&mut hasher);
        r.branch.hash(&mut hasher);
        r.bloated_count.hash(&mut hasher);
        r.has_bulk.hash(&mut hasher);
        r.agents.len().hash(&mut hasher);
        for ag in &r.agents {
            ag.id.hash(&mut hasher);
            (ag.full_w.round() as i32).hash(&mut hasher);
            (ag.compact_w.round() as i32).hash(&mut hasher);
            ag.blocked.hash(&mut hasher);
        }
        r.mutations.len().hash(&mut hasher);
        r.reads.len().hash(&mut hasher);
        for f in r.mutations.iter().chain(r.reads.iter()) {
            f.path.hash(&mut hasher);
            (f.last_action as u8).hash(&mut hasher);
            f.deleted.hash(&mut hasher);
            f.redacted.hash(&mut hasher);
            f.line_count.hash(&mut hasher);
            f.baseline_line_count.hash(&mut hasher);
            f.lines_added.hash(&mut hasher);
            f.lines_removed.hash(&mut hasher);
            f.touch_count.hash(&mut hasher);
            (f.thrash_score >= 50).hash(&mut hasher);
            f.active_mutators.len().hash(&mut hasher);
            f.clones.len().hash(&mut hasher);
            f.signals.oscillating.hash(&mut hasher);
            (f.signals.gutted_pct > 0).hash(&mut hasher);
            (f.signals.stub_count > 0).hash(&mut hasher);
            (f.signals.test_skips_added > 0 || f.signals.test_assertions_dropped > 0)
                .hash(&mut hasher);
            (f.signals.escape_delta > 0).hash(&mut hasher);
            f.signals.secret_leak_line.is_some().hash(&mut hasher);
            display_names.get(&f.path).hash(&mut hasher);
            let age_s = now_ms.saturating_sub(f.last_touched_ms) / 1000;
            let bucket: u8 = if age_s < 20 {
                0
            } else if age_s < 90 {
                1
            } else if age_s < 300 {
                2
            } else {
                3
            };
            bucket.hash(&mut hasher);
        }
    }
    let key = hasher.finish();

    type LayoutCacheEntry = (u64, Vec<PlacedRepoWell>, f32);
    thread_local! {
        static CACHE: RefCell<HashMap<String, LayoutCacheEntry>> =
            RefCell::new(HashMap::new());
    }
    CACHE.with(|cell| {
        if let Some((cached_key, wells, ch)) = cell.borrow().get(host_id)
            && *cached_key == key
        {
            return (wells.clone(), *ch);
        }
        let (wells, ch) = layout_orbital_stage(
            pack_inputs,
            display_names,
            stage_w,
            canvas_avail_h,
            focused_root.is_some(),
            now_ms,
        );
        let mut map = cell.borrow_mut();
        if map.len() > 8 {
            map.clear();
        }
        map.insert(host_id.to_string(), (key, wells.clone(), ch));
        (wells, ch)
    })
}

pub(super) fn offset_well(well: &mut PlacedRepoWell, dx: f32, dy: f32) {
    well.cx += dx;
    well.cy += dy;
    well.crest_x += dx;
    well.crest_y += dy;
    for orb in &mut well.orbs {
        orb.cx += dx;
        orb.cy += dy;
        orb.label_x += dx;
        orb.label_y += dy;
    }
    for beacon in &mut well.beacons {
        beacon.x += dx;
        beacon.y += dy;
    }
    for sec in &mut well.sectors {
        sec.x += dx;
        sec.y += dy;
    }
}

pub(super) fn apply_orb_offsets(
    placed_wells: &mut [PlacedRepoWell],
    max_well_radii: &[f32],
    orb_offsets: &HashMap<(String, String), OrbPlacement>,
    host_id: &str,
) {
    for (well, &max_r) in placed_wells.iter_mut().zip(max_well_radii.iter()) {
        let base_r = well.radius.max(32.0);
        let mut max_reach = base_r;
        let mut any_moved_in_well = false;
        for orb in &mut well.orbs {
            if let Some(&pl) = orb_offsets.get(&(host_id.to_string(), orb.path.clone())) {
                let old_cx = orb.cx;
                let old_cy = orb.cy;
                let mut nx = well.cx + pl.rel[0] * base_r;
                let mut ny = well.cy + pl.rel[1] * base_r;
                let leash = (max_r - orb.r - 18.0).max(48.0);
                let rx = nx - well.cx;
                let ry = ny - well.cy;
                let rd = rx.hypot(ry);
                if rd > leash && rd > 1e-3 {
                    let s = leash / rd;
                    nx = well.cx + rx * s;
                    ny = well.cy + ry * s;
                }
                let dx = nx - old_cx;
                let dy = ny - old_cy;
                orb.cx = nx;
                orb.cy = ny;
                orb.label_x += dx;
                orb.label_y += dy;
                if pl.organized {
                    orb.priority += 450.0;
                }
                any_moved_in_well = true;
                let dist = (orb.cx - well.cx).hypot(orb.cy - well.cy) + orb.r + 22.0;
                max_reach = max_reach.max(dist);
            }
        }
        if any_moved_in_well && max_reach > base_r + 1.0 {
            let new_r = max_reach.min(max_r);
            let delta_r = (new_r - base_r).max(0.0);
            if delta_r > 0.5 {
                well.radius = new_r;
                for sec in &mut well.sectors {
                    let dx = sec.x - well.cx;
                    let dy = sec.y - well.cy;
                    let d = dx.hypot(dy).max(1.0);
                    sec.x += (dx / d) * delta_r;
                    sec.y += (dy / d) * delta_r;
                }
            }
        }
    }
}

pub(super) fn project_wells_for_camera(
    wells: &mut [PlacedRepoWell],
    cam: &OrbitCamera,
    file_by_path: &HashMap<&str, &FileNode>,
    display_names: &HashMap<String, String>,
    stage_w: f32,
) {
    let scale = cam.scale();
    let orb_r_scale = cam.orb_radius_scale();
    let zoom_changed = (scale - 1.0).abs() > 0.01;
    for well in wells.iter_mut() {
        let [sx, sy] = cam.project([well.cx, well.cy]);
        well.cx = sx;
        well.cy = sy;
        well.radius = (well.radius * scale).clamp(36.0, 2400.0);

        for orb in &mut well.orbs {
            let [ox, oy] = cam.project([orb.cx, orb.cy]);
            orb.cx = ox;
            orb.cy = oy;
            orb.r = (orb.r * orb_r_scale).clamp(6.0, 68.0);
            let [lx, ly] = cam.project([orb.label_x, orb.label_y]);
            orb.label_x = lx;
            orb.label_y = ly;
            if zoom_changed && let Some(f) = file_by_path.get(orb.path.as_str()) {
                let label = display_names
                    .get(&f.path)
                    .map(String::as_str)
                    .unwrap_or(&f.filename);
                let target_tier = if scale >= 1.25 && orb.is_mutation {
                    LabelTier::Full
                } else if scale < 0.74 || orb.label_tier == LabelTier::HoverOnly {
                    LabelTier::Compact
                } else {
                    orb.label_tier
                };
                let (lw, lh) =
                    estimate_nameplate_size(f, label, target_tier, orb.is_mutation, stage_w);
                orb.label_w = lw;
                orb.label_h = lh;
            }
        }
        for beacon in &mut well.beacons {
            let [bx, by] = cam.project([beacon.x, beacon.y]);
            beacon.x = bx;
            beacon.y = by;
        }
        if scale < 0.92 {
            well.sectors.clear();
        } else {
            for sec in &mut well.sectors {
                let [tx, ty] = cam.project([sec.x, sec.y]);
                sec.x = tx;
                sec.y = ty;
            }
        }
    }
}

pub(super) fn anchor_active_drag_labels(
    placed_wells: &mut [PlacedRepoWell],
    drag: &OrbDragState,
    file_by_path: &HashMap<&str, &FileNode>,
    render_names: &HashMap<String, String>,
    stage_w: f32,
    view_h: f32,
) {
    for well in placed_wells.iter_mut() {
        if well.root != drag.repo_root {
            continue;
        }
        let mut cluster_indices: Vec<usize> = Vec::new();
        for (oi, orb) in well.orbs.iter_mut().enumerate() {
            if drag.cluster_paths.iter().any(|p| p == &orb.path) {
                if orb.label_tier == LabelTier::HoverOnly {
                    orb.label_tier = if orb.is_mutation {
                        LabelTier::Full
                    } else {
                        LabelTier::Compact
                    };
                    if let Some(f) = file_by_path.get(orb.path.as_str()) {
                        let label = render_names
                            .get(&f.path)
                            .map(String::as_str)
                            .unwrap_or(&f.filename);
                        let (lw, lh) = estimate_nameplate_size(
                            f,
                            label,
                            orb.label_tier,
                            orb.is_mutation,
                            stage_w,
                        );
                        orb.label_w = lw;
                        orb.label_h = lh;
                    }
                }
                let lh = if orb.is_mutation && orb.label_tier == LabelTier::Full {
                    orb.label_h.max(42.0)
                } else {
                    orb.label_h.max(26.0)
                };
                orb.label_h = lh;
                let half_w = orb.label_w * 0.5 + 8.0;
                let half_h = lh * 0.5 + 8.0;
                orb.label_x = orb.cx.clamp(half_w, (stage_w - half_w).max(half_w));
                orb.label_y =
                    (orb.cy + orb.r + lh * 0.5 + 4.0).clamp(half_h, (view_h - half_h).max(half_h));
                cluster_indices.push(oi);
            }
        }
        for _ in 0..2 {
            for a in 0..cluster_indices.len() {
                for b in (a + 1)..cluster_indices.len() {
                    let ia = cluster_indices[a];
                    let ib = cluster_indices[b];
                    let (ax, ay, aw, ah) = (
                        well.orbs[ia].label_x,
                        well.orbs[ia].label_y,
                        well.orbs[ia].label_w,
                        well.orbs[ia].label_h.max(28.0),
                    );
                    let (bx, by, bw, bh) = (
                        well.orbs[ib].label_x,
                        well.orbs[ib].label_y,
                        well.orbs[ib].label_w,
                        well.orbs[ib].label_h.max(28.0),
                    );
                    let overlap_x = (aw + bw) * 0.5 + 6.0 - (ax - bx).abs();
                    let overlap_y = (ah + bh) * 0.5 + 4.0 - (ay - by).abs();
                    if overlap_x > 0.0 && overlap_y > 0.0 {
                        let dir = if by >= ay { 1.0 } else { -1.0 };
                        if well.orbs[ia].path == drag.path {
                            well.orbs[ib].label_y += dir * overlap_y;
                        } else if well.orbs[ib].path == drag.path {
                            well.orbs[ia].label_y -= dir * overlap_y;
                        } else {
                            well.orbs[ia].label_y -= dir * overlap_y * 0.5;
                            well.orbs[ib].label_y += dir * overlap_y * 0.5;
                        }
                    }
                }
            }
        }
    }
}

pub(super) fn estimate_beacon_widths(a: &AgentInfo) -> (f32, f32) {
    let label_chars = a.label.chars().count().min(18);
    let active_subs = a
        .subagents
        .iter()
        .filter(|s| matches!(s.status, AgentStatus::Working | AgentStatus::Blocked))
        .count();
    let sub_chars = if active_subs == 0 { 0 } else { 4 };
    let is_blocked = a.status == AgentStatus::Blocked;
    let has_err = a.bash_error_streak > 0
        || (a.status == AgentStatus::Working && a.last_exit_code.is_some_and(|c| c != 0));
    let state_chars = if is_blocked {
        10
    } else if a.bash_error_streak >= 2 || has_err {
        6
    } else if let Some(ref tool) = a.active_tool {
        3 + tool.chars().count().min(14)
    } else {
        0
    };
    let drift_chars = if let Some(ref dr) = a.drifted_repo {
        5 + dr.chars().count().min(14)
    } else if a.mutated_folders >= 6 {
        11
    } else {
        0
    };
    let raw_full_w = ((label_chars + sub_chars + state_chars + drift_chars) as f32 * 7.6 + 56.0)
        .clamp(132.0, 340.0);
    // Quantize to 24px buckets so rapid tool-name swaps don't bust the orbital layout cache.
    let full_w = ((raw_full_w / 24.0).ceil() * 24.0).clamp(144.0, 360.0);

    let compact_label_chars = a.label.chars().count().min(12);
    let compact_suffix = if is_blocked {
        4
    } else if a.bash_error_streak >= 2 {
        5
    } else {
        0
    };
    let compact_w = ((compact_label_chars + compact_suffix) as f32 * 7.6 + 50.0).clamp(98.0, 178.0);
    (full_w, compact_w)
}
