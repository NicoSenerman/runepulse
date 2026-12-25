use std::cell::RefCell;
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use pulse_protocol::{AgentInfo, AgentStatus, FileNode};
use rune::tok::motion;
use rune::{Color, Cursor, Drag, El, MagnifyEvent, Tx, WheelEvent, col, el, row, text};

use crate::format::{
    build_display_names_capped, file_matched_id, format_compact_age, format_lines_compact,
    middle_truncate,
};
use crate::orbit::chrome::resolve_well_chrome;
use crate::orbit::labels::{estimate_nameplate_size, place_global_labels_for_zoom};
use crate::orbit::layout::{
    AgentPackInput, LabelTier, PlacedRepoWell, RepoPackInput, layout_orbital_stage,
};
use crate::orbit::metrics::{
    action_heat_rgb, compute_heat, is_bloated_alarm, is_contested, is_generated_or_lockfile,
};
use crate::orbit::nodes::{
    build_equatorial_nameplate, build_file_orb_node, build_orbit_agent_beacon,
    build_plate_leader_tick,
};
use crate::orbit::orb_drag::{OrbDragFeel, WellPhysicsModel, compute_max_well_radii};
use crate::orbit::well::{
    AgentTetherSpec, CloneChordSpec, ClonePillSpec, WellDragFeel, add_repo_well_layer,
    build_agent_tether, build_clone_chord, build_clone_midpoint_pill, clone_chord_ctrl,
};
use crate::shaders::CurveMode;
use crate::state::selectors::{PartitionedRepos, partition_host_repos, resolve_tether_target};
use crate::state::{AppState, HostRuntime, StageFilter};
use crate::theme::{TYPE_HUD, TYPE_MICRO, TYPE_MONO, TYPE_REPO};
use crate::views::agent_chip::build_agent_chip;
use crate::views::stage::StageRenderCtx;
use crate::widgets::status_dot;

pub fn build_orbital_constellation(
    ctx: StageRenderCtx<'_>,
    h: &HostRuntime,
    visible_files: &[&FileNode],
) -> El {
    let pal = ctx.pal;
    let max_name_chars = if ctx.stage_w < 680.0 {
        22
    } else if ctx.stage_w < 1040.0 {
        28
    } else {
        34
    };
    let display_names = build_display_names_capped(visible_files, false, max_name_chars);
    let focused_root = ctx
        .s
        .focused_repo
        .as_ref()
        .filter(|(hid, _)| hid == &h.config.id)
        .map(|(_, r)| r.as_str());

    let PartitionedRepos {
        primary: primary_repos,
        quiet_repos,
        quiet_reads: mut quiet_read_files,
    } = partition_host_repos(h, visible_files, focused_root, ctx.s.filter, ctx.now);

    if primary_repos.is_empty() {
        return el().w_full().h(ctx.stage_h.max(320.0)).center().child(
            col()
                .items_center()
                .gap(10.0)
                .child(
                    text("No files match the current filter")
                        .font(TYPE_REPO)
                        .color(pal.muted),
                )
                .child(
                    row()
                        .px(10.0)
                        .py(5.0)
                        .radius(pal.radii.control)
                        .fill(pal.surface)
                        .border(1.0, pal.border)
                        .hover_fill(pal.surface_alt)
                        .on_press(|st: &mut AppState, tx: &mut Tx| {
                            st.clear_focused_repo(tx);
                            st.filter = StageFilter::All;
                        })
                        .child(text("Reset View").font(TYPE_HUD).color(pal.fg_dim)),
                ),
        );
    }

    let file_by_path: HashMap<&str, &FileNode> = visible_files
        .iter()
        .map(|f| (f.path.as_str(), *f))
        .collect();
    let agent_by_id: HashMap<&str, &AgentInfo> =
        h.agents.iter().map(|a| (a.id.as_str(), a)).collect();

    // Only mark the up-to-3 agents actually rendered on each well rim as attached so a 4th+
    // active agent surfaces in the top strip instead of silently vanishing.
    let attached_agent_ids: Vec<&str> = primary_repos
        .iter()
        .flat_map(|r| r.agents.iter().take(3).map(|a| a.id.as_str()))
        .collect();
    let unattached_agents: Vec<&AgentInfo> = h
        .agents
        .iter()
        .filter(|a| {
            focused_root.is_none()
                && !attached_agent_ids.contains(&a.id.as_str())
                && matches!(a.status, AgentStatus::Working | AgentStatus::Blocked)
        })
        .collect();

    // Budget bottom QUIET dock to at most 2 rows so wrapped chips never clip below the viewport.
    let dock_inner_w = (ctx.stage_w - if ctx.in_all_zone { 36.0 } else { 64.0 }).max(260.0);
    let max_dock_repos = if quiet_repos.is_empty() {
        0
    } else {
        ((dock_inner_w / 195.0).floor() as usize).clamp(2, 10)
    };
    let max_dock_reads = if quiet_read_files.is_empty() {
        0
    } else if quiet_repos.is_empty() {
        ((dock_inner_w / 260.0).floor() as usize).clamp(2, 10)
    } else {
        ((dock_inner_w / 270.0).floor() as usize).clamp(1, 5)
    };
    let est_dock_w = 80.0
        + quiet_repos.len().min(max_dock_repos) as f32 * 188.0
        + quiet_read_files.len().min(max_dock_reads) as f32 * 252.0
        + if !quiet_repos.is_empty() && !quiet_read_files.is_empty() {
            72.0
        } else {
            0.0
        };
    let est_dock_rows = if quiet_repos.is_empty() && quiet_read_files.is_empty() {
        0
    } else if est_dock_w > dock_inner_w {
        2
    } else {
        1
    };

    let top_chrome_h = if focused_root.is_some() || !unattached_agents.is_empty() {
        48.0
    } else {
        0.0
    };
    let bottom_dock_h = match est_dock_rows {
        0 => 0.0,
        1 => 56.0,
        _ => 92.0,
    };
    let canvas_avail_h = (ctx.stage_h - top_chrome_h - bottom_dock_h).max(340.0);

    let pack_inputs: Vec<RepoPackInput<'_>> = primary_repos
        .iter()
        .map(|b| {
            let repo_name = b
                .repo_info
                .map(|r| r.name.as_str())
                .unwrap_or_else(|| b.root.rsplit('/').next().unwrap_or(b.root));
            let branch = b.repo_info.and_then(|r| r.branch.as_deref());
            let bloated_count = b
                .mutations
                .iter()
                .chain(b.reads.iter())
                .filter(|f| is_bloated_alarm(f))
                .count();
            let has_bulk = h
                .bulk_notices
                .get(b.root)
                .is_some_and(|&(_, ts)| ctx.now.saturating_sub(ts) <= 20_000);
            RepoPackInput {
                root: b.root,
                repo_name,
                branch,
                bloated_count,
                has_bulk,
                mutations: &b.mutations,
                reads: &b.reads,
                agents: b
                    .agents
                    .iter()
                    .take(3)
                    .map(|a| {
                        let (full_w, compact_w) = estimate_beacon_widths(a);
                        AgentPackInput {
                            id: a.id.clone(),
                            full_w,
                            compact_w,
                            blocked: a.status == AgentStatus::Blocked,
                        }
                    })
                    .collect(),
            }
        })
        .collect();

    let (mut placed_wells, canvas_h) = cached_orbital_layout(
        &h.config.id,
        &pack_inputs,
        &display_names,
        ctx.stage_w,
        canvas_avail_h,
        focused_root,
        ctx.now,
    );

    let host_id = h.config.id.clone();
    // Scope offset flags to currently rendered wells so docked/filtered repos never trigger
    // unnecessary redraws or light up the zoom HUD `Fit` button falsely.
    let has_offsets = focused_root.is_none()
        && placed_wells.iter().any(|w| {
            ctx.s
                .repo_offsets
                .contains_key(&(host_id.clone(), w.root.clone()))
        });
    let has_orb_offsets = placed_wells.iter().any(|w| {
        w.orbs.iter().any(|o| {
            ctx.s
                .orb_offsets
                .contains_key(&(host_id.clone(), o.path.clone()))
        })
    });
    let any_repo_dragging = ctx
        .s
        .repo_drag_motion
        .iter()
        .any(|((hid, _), m)| hid == &host_id && m.dragging);
    let active_orb_drag = ctx
        .s
        .orb_drag
        .as_ref()
        .filter(|d| d.host_id == host_id && d.dragging);
    let cam = &h.camera;
    if !ctx.in_all_zone {
        cam.set_viewport([ctx.stage_w, canvas_avail_h]);
        cam.set_content_height(canvas_h);
    }
    let zoom_scale = if ctx.in_all_zone { 1.0 } else { cam.scale() };
    let camera_active = !ctx.in_all_zone && !cam.is_default();
    let zoom_changed = camera_active && (zoom_scale - 1.0).abs() > 0.01;

    // Apply per-repo user drag offsets in world space so cores + nodes move as a rigid body.
    // Ignore manual offsets when focused on a single repo so the focused stage stays centered.
    if focused_root.is_none() {
        for well in &mut placed_wells {
            if let Some(&[dx, dy]) = ctx
                .s
                .repo_offsets
                .get(&(host_id.clone(), well.root.clone()))
                && (dx.abs() > 0.01 || dy.abs() > 0.01)
            {
                offset_well(well, dx, dy);
            }
        }
    }

    // Snapshot base (pre-orb-offset, pre-camera) well geometry + neighbor-safe max radii.
    let max_well_radii = compute_max_well_radii(&placed_wells);
    let well_physics: Vec<Arc<WellPhysicsModel>> = placed_wells
        .iter()
        .zip(max_well_radii.iter().copied())
        .map(|(w, max_r)| WellPhysicsModel::from_base_well(&host_id, w, max_r, &file_by_path))
        .collect();

    // Apply per-file normalized orb placements in well-local world space and let each membrane
    // breathe organically around pulled-out duplicate clusters without hitting neighbor wells.
    if has_orb_offsets {
        for (well, max_r) in placed_wells.iter_mut().zip(max_well_radii.iter().copied()) {
            let base_r = well.radius.max(32.0);
            let mut max_reach = base_r;
            let mut any_moved_in_well = false;
            for orb in &mut well.orbs {
                if let Some(&pl) = ctx.s.orb_offsets.get(&(host_id.clone(), orb.path.clone())) {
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

    // Semantic zoom projection: spread world positions & membranes by `scale`, grow orbs
    // sub-linearly so dense clusters physically bloom open, relax filename truncation, and
    // re-solve collision-proof nameplates in crisp 1x screen space so hidden labels appear!
    let active_display_names = if !ctx.in_all_zone && (zoom_scale >= 1.22 || zoom_scale <= 0.78) {
        let zoomed_chars = if zoom_scale >= 1.75 {
            58
        } else if zoom_scale >= 1.22 {
            44
        } else {
            (max_name_chars * 3 / 4).max(16)
        };
        Some(build_display_names_capped(
            visible_files,
            false,
            zoomed_chars,
        ))
    } else {
        None
    };
    let render_names = active_display_names.as_ref().unwrap_or(&display_names);

    let has_tidy_flags: Vec<bool> = placed_wells
        .iter()
        .map(|w| {
            !ctx.in_all_zone
                && w.orbs.iter().any(|o| {
                    ctx.s
                        .orb_offsets
                        .contains_key(&(host_id.clone(), o.path.clone()))
                })
        })
        .collect();

    if camera_active {
        project_wells_for_camera(
            &mut placed_wells,
            cam,
            &file_by_path,
            render_names,
            ctx.stage_w,
        );
    }

    let view_h = if ctx.in_all_zone {
        canvas_h
    } else {
        canvas_avail_h
    };

    // Re-solve repo crests & orbiting beacons globally after camera zoom/pan, orb expansion,
    // or manual repo moves so zooming out simplifies crests & folds multi-beacons cleanly.
    let need_chrome_resolve =
        camera_active || has_orb_offsets || (has_offsets && !any_repo_dragging);
    if need_chrome_resolve {
        let chrome_h = if camera_active {
            view_h
        } else {
            canvas_h.max(view_h)
        };
        resolve_well_chrome(
            &mut placed_wells,
            ctx.stage_w,
            chrome_h,
            zoom_scale,
            camera_active,
            has_orb_offsets,
            ctx.in_all_zone,
            &has_tidy_flags,
        );
    }

    // Keep labels crisp and screenshot-ready around pulled orbs & zoomed views:
    // - While actively dragging an orb, keep unrelated labels rock-steady (even when zoomed!)
    //   and cleanly anchor only the pulled clone cluster's nameplates beneath their orbs.
    // - Once released (or when zoomed without an active orb drag), run global collision-free
    //   placement so zero text overlaps in screenshots.
    if let Some(drag) = active_orb_drag {
        for well in &mut placed_wells {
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
                                ctx.stage_w,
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
                    orb.label_x = orb.cx.clamp(half_w, (ctx.stage_w - half_w).max(half_w));
                    orb.label_y = (orb.cy + orb.r + lh * 0.5 + 4.0)
                        .clamp(half_h, (view_h - half_h).max(half_h));
                    cluster_indices.push(oi);
                }
            }
            // Fast 2-pass non-overlap nudge among pulled cluster labels so twins never stack.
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
    } else if zoom_changed || has_orb_offsets || (has_offsets && !any_repo_dragging) {
        let label_h = if camera_active {
            view_h
        } else {
            canvas_h.max(view_h)
        };
        let prev_hidden: Vec<bool> = placed_wells.iter().map(|w| w.hidden_labels > 0).collect();
        place_global_labels_for_zoom(
            &mut placed_wells,
            ctx.stage_w,
            label_h,
            focused_root.is_some(),
            zoom_scale,
            camera_active,
        );
        // If any well gained/lost `+N more` during zoom/orb label placement, update crest width
        // and re-solve once so the crest never clips or collides with newly placed labels.
        let hidden_flipped = placed_wells
            .iter()
            .zip(prev_hidden.iter())
            .any(|(w, &had)| (w.hidden_labels > 0) != had);
        if hidden_flipped {
            resolve_well_chrome(
                &mut placed_wells,
                ctx.stage_w,
                label_h,
                zoom_scale,
                camera_active,
                has_orb_offsets,
                ctx.in_all_zone,
                &has_tidy_flags,
            );
            place_global_labels_for_zoom(
                &mut placed_wells,
                ctx.stage_w,
                label_h,
                focused_root.is_some(),
                zoom_scale,
                camera_active,
            );
        }
    }
    let cull_pad = 160.0;
    let in_view_pt = |x: f32, y: f32, pad: f32| -> bool {
        if ctx.in_all_zone {
            return true;
        }
        x >= -pad && x <= ctx.stage_w + pad && y >= -pad && y <= view_h + pad
    };

    // Only allow dragging repo wells in normal 100% constellation mode: zoomed-out (< 85%) overview
    // and zoomed-in (> 105%) pan cleanly everywhere, and focused single-repo wells stay centered.
    let allow_well_drag =
        !ctx.in_all_zone && focused_root.is_none() && (0.85..=1.05).contains(&zoom_scale);

    let mut canvas = el()
        .key(format!("orbital-canvas-{host_id}"))
        .w(ctx.stage_w)
        .h(view_h);

    // Layer 1: Repo Gravity Wells + Floating Crests
    for (well, bucket) in placed_wells.iter().zip(primary_repos.iter()) {
        if !in_view_pt(well.cx, well.cy, well.radius + 80.0) {
            continue;
        }
        canvas = add_repo_well_layer(
            canvas,
            ctx,
            h,
            well,
            bucket,
            focused_root.is_some(),
            allow_well_drag,
        );
    }

    // Pre-collect visible nameplate rects + orb circles so `≈ NL` clone pills pick clean,
    // non-overlapping positions along each chord instead of getting sliced behind cards.
    let mut plate_rects: Vec<[f32; 4]> = Vec::new();
    let mut orb_circles: Vec<[f32; 3]> = Vec::new();
    for well in &placed_wells {
        for orb in &well.orbs {
            orb_circles.push([orb.cx, orb.cy, orb.r]);
            if orb.label_tier != LabelTier::HoverOnly {
                let lh = if orb.is_mutation && orb.label_tier == LabelTier::Full {
                    orb.label_h.max(42.0)
                } else {
                    orb.label_h.max(26.0)
                };
                plate_rects.push([
                    orb.label_x - orb.label_w * 0.5,
                    orb.label_y - lh * 0.5,
                    orb.label_x + orb.label_w * 0.5,
                    orb.label_y + lh * 0.5,
                ]);
            }
        }
    }
    let mut placed_pill_rects: Vec<[f32; 4]> = Vec::new();

    // Layer 2a: Harmonic Violet Clone Chords between twin / duplicated files inside each well
    let mut drawn_clones: HashSet<(&str, &str)> = HashSet::new();
    for well in &placed_wells {
        let feel = WellDragFeel::for_repo(ctx.s, &host_id, &well.root, ctx.now, ctx.reduced_motion);
        let orb_drag_in_well = ctx.s.orb_drag.as_ref().filter(|d| {
            d.host_id == host_id
                && d.repo_root == well.root
                && (d.dragging
                    || d.released_ms
                        .is_some_and(|ts| ctx.now.saturating_sub(ts) < 1_100))
        });
        let orb_by_path: HashMap<&str, &crate::orbit::layout::PlacedOrb> =
            well.orbs.iter().map(|o| (o.path.as_str(), o)).collect();
        for orb in &well.orbs {
            let Some(file) = file_by_path.get(orb.path.as_str()) else {
                continue;
            };
            for link in &file.clones {
                let Some(peer_orb) = orb_by_path.get(link.peer_path.as_str()) else {
                    continue;
                };
                if !in_view_pt(orb.cx, orb.cy, cull_pad)
                    && !in_view_pt(peer_orb.cx, peer_orb.cy, cull_pad)
                {
                    continue;
                }
                // Canonicalize `(a, b)` order so keyed chord/pill elements never flip across mutations.
                let (a, b) = if orb.path <= peer_orb.path {
                    (orb, *peer_orb)
                } else {
                    (*peer_orb, orb)
                };
                if !drawn_clones.insert((a.path.as_str(), b.path.as_str())) {
                    continue;
                }
                let hovered_pair = ctx
                    .s
                    .hovered_file
                    .as_ref()
                    .is_some_and(|(hid, p)| hid == &host_id && (p == &a.path || p == &b.path));
                let in_drag_cluster = orb_drag_in_well.is_some_and(|d| {
                    d.cluster_paths.iter().any(|p| p == &a.path)
                        && d.cluster_paths.iter().any(|p| p == &b.path)
                });
                let organized_pair = ctx
                    .s
                    .orb_offsets
                    .get(&(host_id.clone(), a.path.clone()))
                    .is_some_and(|p| p.organized)
                    || ctx
                        .s
                        .orb_offsets
                        .get(&(host_id.clone(), b.path.clone()))
                        .is_some_and(|p| p.organized);
                let tension = orb_drag_in_well
                    .map(|d| d.tension_for_pair(&a.path, &b.path))
                    .unwrap_or(0.0);
                let release_t = orb_drag_in_well
                    .filter(|d| !d.dragging && in_drag_cluster)
                    .and_then(|d| d.released_t)
                    .unwrap_or(-1.0);
                let drag_vel = orb_drag_in_well
                    .filter(|d| d.dragging && in_drag_cluster)
                    .map(|d| d.vel)
                    .unwrap_or([0.0, 0.0]);
                let chord_spring = if let Some(d) = orb_drag_in_well
                    && !ctx.reduced_motion
                {
                    if d.dragging {
                        if in_drag_cluster {
                            rune::Spring::new(0.05, 0.0)
                        } else {
                            rune::Spring::new(0.075, 0.0)
                        }
                    } else if in_drag_cluster {
                        let rt = d.release_tension.clamp(0.0, 1.0);
                        rune::Spring::new(0.34 + rt * 0.08, 0.26 + rt * 0.18)
                    } else {
                        rune::Spring::new(0.30, 0.20)
                    }
                } else {
                    feel.tether_spring
                };
                let intensity = if in_drag_cluster || hovered_pair {
                    1.0
                } else if orb_drag_in_well.is_some_and(|d| d.dragging) {
                    0.22
                } else if organized_pair || ctx.s.spotlight_away || zoom_scale >= 1.25 {
                    0.86
                } else {
                    0.58
                };
                // Keep active cluster chords (+10 -> 12..16) cleanly behind twin orbs (18) & grabbed orb (30).
                let chord_z = feel.z_lift + if in_drag_cluster { 10 } else { 0 };
                canvas = canvas.child(build_clone_chord(CloneChordSpec {
                    host_id: &host_id,
                    a,
                    b,
                    well,
                    rgb: pal.purple_rgb,
                    intensity,
                    tension,
                    release_t,
                    drag_vel,
                    animate_gpu: ctx.animate_gpu,
                    frame_spring: chord_spring,
                    z_lift: chord_z,
                }));
                let promoted_pill = hovered_pair || (in_drag_cluster && orb_drag_in_well.is_some());
                if zoom_scale >= 1.30 || organized_pair || promoted_pill {
                    let sag_tension = if release_t >= 0.0 { 0.0 } else { tension };
                    let (ctrl_x, ctrl_y) = clone_chord_ctrl(a, b, well, sag_tension, drag_vel);
                    if let Some((bx, by, rect)) = find_clean_clone_pill_pos(
                        a,
                        b,
                        ctrl_x,
                        ctrl_y,
                        &plate_rects,
                        &orb_circles,
                        &placed_pill_rects,
                        promoted_pill,
                    ) {
                        placed_pill_rects.push(rect);
                        canvas = canvas.child(build_clone_midpoint_pill(ClonePillSpec {
                            host_id: &host_id,
                            a,
                            b,
                            bx,
                            by,
                            shared_lines: link.shared_lines,
                            is_stem_twin: link.is_stem_twin,
                            promoted: promoted_pill,
                            frame_spring: chord_spring,
                            z_lift: chord_z,
                            pal,
                        }));
                    }
                }
            }
        }
    }

    // Layer 2b: Live Agent -> File Energy Tethers (with thrash stutter + converging contention beams)
    for (well, bucket) in placed_wells.iter().zip(primary_repos.iter()) {
        let feel = WellDragFeel::for_repo(ctx.s, &host_id, &well.root, ctx.now, ctx.reduced_motion);
        for beacon in &well.beacons {
            for aid in std::iter::once(&beacon.agent_id).chain(beacon.extra_agent_ids.iter()) {
                let Some(agent) = agent_by_id.get(aid.as_str()) else {
                    continue;
                };
                let mut targets = Vec::new();
                if let Some(primary) = resolve_tether_target(agent, well, bucket, &file_by_path) {
                    targets.push(primary);
                }
                // Also draw converging tether onto any contested file this agent is actively mutating
                for orb in &well.orbs {
                    if targets.iter().any(|t| t.path == orb.path) {
                        continue;
                    }
                    if let Some(f) = file_by_path.get(orb.path.as_str())
                        && is_contested(f)
                        && f.active_mutators.iter().any(|a| a == &agent.id)
                    {
                        targets.push(orb);
                    }
                }

                for target in targets {
                    if !in_view_pt(beacon.x, beacon.y, cull_pad)
                        && !in_view_pt(target.cx, target.cy, cull_pad)
                    {
                        continue;
                    }
                    let is_active_target =
                        agent.active_path.as_deref() == Some(target.path.as_str());
                    let ag_hovered = ctx.s.is_agent_hovered(&host_id, &agent.id);
                    let file_hovered = ctx
                        .s
                        .hovered_file
                        .as_ref()
                        .is_some_and(|(hid, p)| hid == &host_id && p == &target.path);
                    let dimmed = ctx.s.any_agent_hovered() && !ag_hovered;
                    let target_file = file_by_path.get(target.path.as_str()).copied();
                    let is_thrash = target_file.is_some_and(|f| f.thrash_score >= 50)
                        || agent.bash_error_streak >= 2;
                    let tether_rgb = if agent.status == AgentStatus::Blocked {
                        pal.yellow_rgb
                    } else if is_thrash {
                        pal.coral_rgb
                    } else if let Some(f) = target_file {
                        let hm = compute_heat(f, ctx.now);
                        action_heat_rgb(f, hm.heat.max(0.65), pal)
                    } else {
                        pal.amber_rgb
                    };
                    let base_intensity = if dimmed {
                        0.12
                    } else if ag_hovered || file_hovered || is_thrash {
                        1.0
                    } else if is_active_target {
                        0.88
                    } else {
                        0.46
                    };
                    let target_orb_feel = OrbDragFeel::for_orb(
                        ctx.s,
                        &host_id,
                        &well.root,
                        &target.path,
                        ctx.now,
                        ctx.reduced_motion,
                        feel.tether_spring,
                    );
                    let intensity = if active_orb_drag.is_some() && !target_orb_feel.in_cluster {
                        base_intensity * 0.35
                    } else if feel.grabbed {
                        base_intensity * 0.78
                    } else {
                        base_intensity
                    };
                    let target_is_fresh =
                        target_file.is_some_and(|f| compute_heat(f, ctx.now).freshness > 0.01);
                    canvas = canvas.child(build_agent_tether(AgentTetherSpec {
                        host_id: &host_id,
                        agent_id: &agent.id,
                        beacon,
                        target,
                        well,
                        rgb: tether_rgb,
                        intensity,
                        animated: ctx.animate_gpu
                            && (target_is_fresh || ag_hovered || (is_active_target && is_thrash)),
                        mode: if is_thrash {
                            CurveMode::ThrashTether
                        } else {
                            CurveMode::Tether
                        },
                        frame_spring: target_orb_feel.spring,
                        z_lift: feel.z_lift + target_orb_feel.z_boost,
                    }));
                }
            }
        }
    }

    // Layer 3: Mass-Scaled Volumetric File Orbs + Displaced Nameplate Leader Ticks
    for (wi, well) in placed_wells.iter().enumerate() {
        let feel = WellDragFeel::for_repo(ctx.s, &host_id, &well.root, ctx.now, ctx.reduced_motion);
        for (oi, orb) in well.orbs.iter().enumerate() {
            let is_drag_target = ctx.s.orb_drag.as_ref().is_some_and(|d| {
                d.host_id == host_id
                    && d.path == orb.path
                    && (d.dragging || d.released_ms.is_none())
            });
            if !is_drag_target && !in_view_pt(orb.cx, orb.cy, orb.r + 48.0) {
                continue;
            }
            if let Some(file) = file_by_path.get(orb.path.as_str()) {
                let base_spring =
                    feel.orb_spring(file.line_count, is_generated_or_lockfile(&file.filename));
                let orb_feel = OrbDragFeel::for_orb(
                    ctx.s,
                    &host_id,
                    &well.root,
                    &file.path,
                    ctx.now,
                    ctx.reduced_motion,
                    base_spring,
                );
                let drag_ctx = (!ctx.in_all_zone).then(|| (Arc::clone(&well_physics[wi]), oi));
                canvas = canvas.child(build_file_orb_node(
                    ctx,
                    &host_id,
                    file,
                    orb,
                    orb_feel,
                    drag_ctx,
                    feel.z_lift,
                ));
                if let Some(tick) = build_plate_leader_tick(
                    ctx,
                    &host_id,
                    file,
                    orb,
                    orb_feel.spring,
                    feel.z_lift + orb_feel.z_boost,
                ) {
                    canvas = canvas.child(tick);
                }
            }
        }
    }

    // Layer 4a: Persistent Equatorial HUD Transponder Nameplates (collision-free)
    let mut promoted_plates = Vec::new();
    for (wi, well) in placed_wells.iter().enumerate() {
        let feel = WellDragFeel::for_repo(ctx.s, &host_id, &well.root, ctx.now, ctx.reduced_motion);
        for (oi, orb) in well.orbs.iter().enumerate() {
            let Some(file) = file_by_path.get(orb.path.as_str()) else {
                continue;
            };
            let base_spring =
                feel.orb_spring(file.line_count, is_generated_or_lockfile(&file.filename));
            let orb_feel = OrbDragFeel::for_orb(
                ctx.s,
                &host_id,
                &well.root,
                &file.path,
                ctx.now,
                ctx.reduced_motion,
                base_spring,
            );
            let drag_ctx = (!ctx.in_all_zone).then(|| (Arc::clone(&well_physics[wi]), oi));
            let is_drag_target = ctx.s.orb_drag.as_ref().is_some_and(|d| {
                d.host_id == host_id
                    && d.path == file.path
                    && (d.dragging || d.released_ms.is_none())
            });
            let hovered = ctx
                .s
                .hovered_file
                .as_ref()
                .is_some_and(|(hid, p)| hid == &host_id && p == &file.path);
            let inspected_docked = ctx.is_docked
                && ctx.inspected_id == Some(file_matched_id(&host_id, &file.path).as_str());
            if hovered || inspected_docked || orb_feel.grabbed || is_drag_target {
                if is_drag_target || in_view_pt(orb.cx, orb.cy, 220.0) {
                    promoted_plates.push((file, orb, orb_feel, drag_ctx, feel.z_lift));
                }
                continue;
            }
            if orb.label_tier == LabelTier::HoverOnly
                || !in_view_pt(orb.label_x, orb.label_y, 200.0)
            {
                continue;
            }
            let label = render_names
                .get(&file.path)
                .map(String::as_str)
                .unwrap_or(&file.filename);
            canvas = canvas.child(build_equatorial_nameplate(
                ctx,
                &host_id,
                file,
                orb,
                label,
                false,
                orb_feel,
                drag_ctx,
                feel.z_lift,
            ));
        }
    }

    // Layer 5: Orbiting Agent Beacons
    for well in &placed_wells {
        let feel = WellDragFeel::for_repo(ctx.s, &host_id, &well.root, ctx.now, ctx.reduced_motion);
        for beacon in &well.beacons {
            if !in_view_pt(beacon.x, beacon.y, beacon.w) {
                continue;
            }
            if let Some(agent) = agent_by_id.get(beacon.agent_id.as_str()) {
                let mut blocked_total = 0usize;
                let mut any_err = false;
                for aid in std::iter::once(&beacon.agent_id).chain(beacon.extra_agent_ids.iter()) {
                    if let Some(ag) = agent_by_id.get(aid.as_str()) {
                        if ag.status == AgentStatus::Blocked {
                            blocked_total += 1;
                        }
                        if ag.bash_error_streak > 0
                            || (ag.status == AgentStatus::Working
                                && ag.last_exit_code.is_some_and(|c| c != 0))
                        {
                            any_err = true;
                        }
                    }
                }
                let focus_repo_on_click = (focused_root.is_none()
                    && !beacon.extra_agent_ids.is_empty())
                .then(|| well.root.clone());
                canvas = canvas.child(build_orbit_agent_beacon(
                    ctx,
                    h,
                    agent,
                    beacon,
                    blocked_total,
                    any_err,
                    focus_repo_on_click,
                    feel.beacon_spring,
                    feel.beacon_tilt,
                    feel.z_lift,
                ));
            }
        }
    }

    // Layer 6: Promoted Hovered / Dragged / Docked-Inspected Nameplate on top of everything
    for (file, orb, orb_feel, drag_ctx, z_lift) in promoted_plates {
        let label = render_names
            .get(&file.path)
            .map(String::as_str)
            .unwrap_or(&file.filename);
        canvas = canvas.child(build_equatorial_nameplate(
            ctx, &host_id, file, orb, label, true, orb_feel, drag_ctx, z_lift,
        ));
    }

    let mut page = col()
        .key(format!("stage-page-{host_id}"))
        .w_full()
        .h_full()
        .mount_whole();
    if focused_root.is_some() || !unattached_agents.is_empty() {
        let mut strip = row()
            .key(format!("stage-strip-{host_id}"))
            .w_full()
            .items_center()
            .gap(10.0)
            .px(if ctx.in_all_zone { 4.0 } else { 18.0 })
            .pt(10.0)
            .flex_wrap();
        if let Some(fr) = focused_root {
            let rname = fr.rsplit('/').next().unwrap_or(fr);
            strip = strip
                .child(
                    row()
                        .key("focused-repo-bar")
                        .px(10.0)
                        .py(5.0)
                        .radius(pal.radii.control)
                        .fill(pal.surface)
                        .border(1.0, pal.border)
                        .hover_fill(pal.surface_alt)
                        .press_scale(0.97)
                        .motion(motion::SNAP)
                        .on_press(|st: &mut AppState, tx: &mut Tx| st.clear_focused_repo(tx))
                        .child(text("← All orbits (Esc)").font(TYPE_HUD).color(pal.fg_dim)),
                )
                .child(
                    text(format!("FOCUSED · {rname}"))
                        .font(TYPE_MICRO)
                        .color(pal.accent),
                );
        }
        if !unattached_agents.is_empty() {
            strip = strip.child(text("OTHER AGENTS").font(TYPE_MICRO).color(pal.muted));
        }
        for a in unattached_agents.into_iter().take(6) {
            strip = strip.child(build_agent_chip(ctx.s, h, a, pal, true));
        }
        page = page.child(strip);
    }

    // Interactive semantic spatial stage on single-host Orbital view:
    // - Wheel / pinch zooms organically around cursor while keeping HUD text crisp at 1x,
    //   blooming orbs apart and unmasking hidden labels & clone similarity pills.
    // - Drag empty space (or well interior when zoomed) pans 1:1; double-click or `0` glides home.
    let stage_body = if !ctx.in_all_zone {
        let scale_pct = (zoom_scale * 100.0).round() as i32;
        let dirty = !cam.is_default() || has_offsets || has_orb_offsets;
        let pan_cursor = if cam.is_dragging() {
            Cursor::Grabbing
        } else if !cam.is_default() || canvas_h > canvas_avail_h + 2.0 {
            Cursor::Grab
        } else {
            Cursor::Default
        };
        let zoom_hud = build_zoom_controls(pal, scale_pct, dirty);
        el().key(format!("zoom-stage-wrap-{host_id}"))
            .w(ctx.stage_w)
            .h(canvas_avail_h)
            .clip_soft(0.0)
            .fill(Color::TRANSPARENT)
            .cursor(pan_cursor)
            .on_wheel(|st: &mut AppState, ev: WheelEvent, tx: &mut Tx| {
                st.active_camera_mut().handle_wheel(ev, tx)
            })
            .on_magnify(|st: &mut AppState, ev: MagnifyEvent, tx: &mut Tx| {
                st.active_camera_mut().handle_magnify(ev, tx)
            })
            .on_drag(|st: &mut AppState, d: &mut Drag, tx: &mut Tx| {
                if st.active_camera_mut().handle_drag(d, tx) {
                    st.reset_active_zoom(tx);
                }
            })
            .child(canvas)
            .child(
                el().key(format!("zoom-hud-pos-{host_id}"))
                    .absolute(
                        (ctx.stage_w - 178.0).max(8.0),
                        (canvas_avail_h - 38.0).max(8.0),
                    )
                    .paint_order(70)
                    .child(zoom_hud),
            )
    } else {
        canvas
    };

    page = page.child(stage_body);

    if !quiet_repos.is_empty() || !quiet_read_files.is_empty() {
        quiet_read_files.sort_by(|a, b| a.0.cmp(b.0).then_with(|| a.1.filename.cmp(&b.1.filename)));
        let dock_label = if !quiet_repos.is_empty() {
            "QUIET REPOS"
        } else {
            "QUIET READS"
        };
        let mut qrow = row()
            .key(format!("quiet-reads-{}", h.config.id))
            .w_full()
            .items_center()
            .gap(8.0)
            .flex_wrap()
            .px(14.0)
            .py(8.0)
            .radius(pal.radii.panel)
            .fill(pal.tint(pal.surface, if pal.dark { 0.72 } else { 0.86 }))
            .border(1.0, pal.panel_outline)
            .child(text(dock_label).font(TYPE_MICRO).color(pal.muted));
        for qr in quiet_repos.iter().take(max_dock_repos) {
            let hid = h.config.id.clone();
            let root = qr.root.to_string();
            let age = format_compact_age(qr.last_touched_ms, ctx.now);
            let count_txt = if qr.edits > 0 {
                format!("{}e", qr.edits)
            } else {
                format!("{}r", qr.reads)
            };
            let dot_col = if qr.edits > 0 {
                pal.tint(pal.edit_amber, 0.72)
            } else {
                pal.tint(pal.read_cyan, 0.72)
            };
            let mut chip = row()
                .key(format!("qrepo-{hid}-{root}"))
                .items_center()
                .gap(5.5)
                .px(8.0)
                .py(3.0)
                .radius(pal.radii.control)
                .fill(pal.tint(pal.surface_alt, if pal.dark { 0.50 } else { 0.65 }))
                .border(1.0, pal.border_subtle)
                .hover_fill(pal.surface_elevated)
                .press_scale(0.98)
                .motion(motion::SNAP)
                .on_press(move |st: &mut AppState, tx: &mut Tx| {
                    st.focus_repo(hid.clone(), root.clone(), tx);
                })
                .child(status_dot(5.0, dot_col))
                .child(
                    text(middle_truncate(qr.repo_name, 16))
                        .font(TYPE_MONO)
                        .color(pal.fg_dim),
                )
                .child(text(count_txt).font(TYPE_MONO).color(pal.muted));
            if qr.bloated > 0 {
                chip = chip.child(
                    text(format!("▲{}", qr.bloated))
                        .font(TYPE_MONO)
                        .color(pal.bloat_color(qr.max_bloated_lines)),
                );
            }
            chip = chip
                .child(text(format!("· {age}")).font(TYPE_MONO).color(pal.muted))
                .child(text("↗").font(TYPE_MICRO).color(pal.muted));
            qrow = qrow.child(chip);
        }
        if quiet_repos.len() > max_dock_repos {
            qrow = qrow.child(
                text(format!("+{} repos", quiet_repos.len() - max_dock_repos))
                    .font(TYPE_MONO)
                    .color(pal.muted),
            );
        }
        if !quiet_repos.is_empty() && !quiet_read_files.is_empty() {
            qrow = qrow
                .child(el().w(1.0).h(14.0).fill(pal.panel_outline))
                .child(text("READS").font(TYPE_MICRO).color(pal.muted));
        }
        let total_qr = quiet_read_files.len();
        for (rname, f) in quiet_read_files.into_iter().take(max_dock_reads) {
            let hid = h.config.id.clone();
            let path = f.path.clone();
            let mid = file_matched_id(&hid, &path);
            let age = format_compact_age(f.last_touched_ms, ctx.now);
            let meta = match f.line_count.filter(|&n| n > 0) {
                Some(n) => format!("{} · {age}", format_lines_compact(n)),
                None => age,
            };
            qrow = qrow.child(
                row()
                    .key(format!("qr-{hid}-{path}"))
                    .items_center()
                    .gap(6.0)
                    .px(8.0)
                    .py(3.0)
                    .radius(pal.radii.control)
                    .fill(Color::TRANSPARENT)
                    .hover_fill(pal.tint(pal.read_cyan, 0.12))
                    .press_scale(0.98)
                    .motion(motion::SNAP)
                    .on_press(move |st: &mut AppState, tx: &mut Tx| {
                        st.touch_interaction();
                        st.open_file_inspector(hid.clone(), path.clone(), mid.clone(), tx);
                    })
                    .child(status_dot(5.0, pal.tint(pal.read_cyan, 0.76)))
                    .child(
                        text(middle_truncate(rname, 14))
                            .font(TYPE_MONO)
                            .color(pal.muted),
                    )
                    .child(
                        text(middle_truncate(&f.filename, 24))
                            .font(TYPE_MONO)
                            .color(pal.fg_dim),
                    )
                    .child(text(meta).font(TYPE_MONO).color(pal.muted)),
            );
        }
        if total_qr > max_dock_reads {
            qrow = qrow.child(
                text(format!("+{} reads", total_qr - max_dock_reads))
                    .font(TYPE_MONO)
                    .color(pal.muted),
            );
        }
        page = page.child(
            col()
                .key(format!("qr-wrap-{host_id}"))
                .w_full()
                .px(if ctx.in_all_zone { 4.0 } else { 18.0 })
                .pb(10.0)
                .child(qrow),
        );
    }

    page
}

fn cached_orbital_layout(
    host_id: &str,
    pack_inputs: &[RepoPackInput<'_>],
    display_names: &HashMap<String, String>,
    stage_w: f32,
    canvas_avail_h: f32,
    focused_root: Option<&str>,
    now_ms: u64,
) -> (Vec<crate::orbit::layout::PlacedRepoWell>, f32) {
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
            // Coarse heat bucket prevents unnecessary O(N^2) repacking on every 1Hz cooldown tick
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

    type LayoutCacheEntry = (u64, Vec<crate::orbit::layout::PlacedRepoWell>, f32);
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

fn offset_well(well: &mut PlacedRepoWell, dx: f32, dy: f32) {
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

fn project_wells_for_camera(
    wells: &mut [PlacedRepoWell],
    cam: &crate::orbit::camera::OrbitCamera,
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
            // Always project existing label anchors so zoomed orb drags keep bystander labels steady.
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

/// Finds a clean, non-overlapping point along the quadratic clone chord for its `≈ NL` badge.
/// Prefers the true midpoint (`t = 0.50`) first so organized clusters read cleanly in screenshots.
#[allow(clippy::too_many_arguments)]
fn find_clean_clone_pill_pos(
    a: &crate::orbit::layout::PlacedOrb,
    b: &crate::orbit::layout::PlacedOrb,
    ctrl_x: f32,
    ctrl_y: f32,
    plate_rects: &[[f32; 4]],
    orb_circles: &[[f32; 3]],
    placed_pills: &[[f32; 4]],
    promoted: bool,
) -> Option<(f32, f32, [f32; 4])> {
    const PILL_HW: f32 = 30.0;
    const PILL_HH: f32 = 10.0;
    let candidates = [0.50_f32, 0.42, 0.58, 0.34, 0.66];
    let mut fallback: Option<(f32, f32, [f32; 4])> = None;

    for &t in &candidates {
        let inv = 1.0 - t;
        let bx = inv * inv * a.cx + 2.0 * inv * t * ctrl_x + t * t * b.cx;
        let by = inv * inv * a.cy + 2.0 * inv * t * ctrl_y + t * t * b.cy;
        let rect = [bx - PILL_HW, by - PILL_HH, bx + PILL_HW, by + PILL_HH];
        if fallback.is_none() {
            fallback = Some((bx, by, rect));
        }

        let hits_pill = placed_pills.iter().any(|p| {
            rect[0] < p[2] + 4.0
                && rect[2] + 4.0 > p[0]
                && rect[1] < p[3] + 3.0
                && rect[3] + 3.0 > p[1]
        });
        if hits_pill {
            continue;
        }
        let hits_plate = plate_rects.iter().any(|p| {
            rect[0] < p[2] + 3.0
                && rect[2] + 3.0 > p[0]
                && rect[1] < p[3] + 2.0
                && rect[3] + 2.0 > p[1]
        });
        if hits_plate {
            continue;
        }
        let hits_orb = orb_circles.iter().any(|c| {
            let cx = c[0].clamp(rect[0], rect[2]);
            let cy = c[1].clamp(rect[1], rect[3]);
            (c[0] - cx).hypot(c[1] - cy) < c[2] - 2.0
        });
        if !hits_orb {
            return Some((bx, by, rect));
        }
    }

    // Active hovered/dragged bonds always surface their pill at the midpoint; resting bonds skip
    // when congested rather than peeking out half-sliced behind a nameplate.
    if promoted { fallback } else { None }
}

fn build_zoom_controls(pal: &crate::theme::Palette, scale_pct: i32, dirty: bool) -> El {
    let mut bar = row()
        .key("zoom-controls")
        .items_center()
        .gap(4.0)
        .px(6.0)
        .py(3.0)
        .radius(pal.radii.pill)
        .fill(pal.tint(pal.bg, if pal.dark { 0.88 } else { 0.94 }))
        .border(1.0, pal.panel_outline)
        .child(
            row()
                .key("zoom-out-btn")
                .px(6.0)
                .py(2.0)
                .radius(pal.radii.control)
                .hover_fill(pal.surface_elevated)
                .on_press(|st: &mut AppState, tx: &mut Tx| st.zoom_active_by(0.8, tx))
                .child(text("−").font(TYPE_MONO).color(pal.fg_dim)),
        )
        .child(
            text(format!("{scale_pct}%"))
                .font(TYPE_MONO)
                .color(if dirty { pal.accent } else { pal.muted }),
        )
        .child(
            row()
                .key("zoom-in-btn")
                .px(6.0)
                .py(2.0)
                .radius(pal.radii.control)
                .hover_fill(pal.surface_elevated)
                .on_press(|st: &mut AppState, tx: &mut Tx| st.zoom_active_by(1.25, tx))
                .child(text("+").font(TYPE_MONO).color(pal.fg_dim)),
        )
        .child(
            row()
                .key("zoom-fit-btn")
                .px(6.0)
                .py(2.0)
                .radius(pal.radii.control)
                .hover_fill(pal.surface_elevated)
                .on_press(|st: &mut AppState, tx: &mut Tx| st.reset_active_zoom(tx))
                .child(
                    text("Fit")
                        .font(TYPE_MONO)
                        .color(if dirty { pal.fg } else { pal.muted }),
                ),
        );
    if pal.radii.pill > 0.0 {
        bar = bar.continuous_corners();
    }
    bar
}

fn estimate_beacon_widths(a: &AgentInfo) -> (f32, f32) {
    let label_chars = a.label.chars().count().min(18);
    let sub_chars = if a.subagents.is_empty() { 0 } else { 4 };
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
    let full_w = ((label_chars + sub_chars + state_chars + drift_chars) as f32 * 7.6 + 56.0)
        .clamp(132.0, 340.0);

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
