mod chords;
mod entities;
mod hud;
mod projection;

use std::collections::HashMap;
use std::sync::Arc;

use pulse_protocol::{AgentInfo, AgentStatus, FileNode};
use rune::{Color, Cursor, Drag, El, MagnifyEvent, Tx, WheelEvent, col, el};

use crate::format::build_display_names_capped;
use crate::orbit::chrome::{ChromeResolveOpts, resolve_well_chrome};
use crate::orbit::labels::place_global_labels_for_zoom;
use crate::orbit::layout::{AgentPackInput, RepoPackInput};
use crate::orbit::metrics::is_bloated_alarm;
use crate::orbit::orb_drag::{WellPhysicsModel, compute_max_well_radii};
use crate::orbit::well::add_repo_well_layer;
use crate::state::selectors::{PartitionedRepos, partition_host_repos};
use crate::state::{AppState, HostRuntime};
use crate::views::stage::StageRenderCtx;

pub(super) struct ViewCull {
    pub in_all_zone: bool,
    pub stage_w: f32,
    pub view_h: f32,
}

impl ViewCull {
    pub(super) fn in_view(&self, x: f32, y: f32, pad: f32) -> bool {
        if self.in_all_zone {
            return true;
        }
        x >= -pad && x <= self.stage_w + pad && y >= -pad && y <= self.view_h + pad
    }
}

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
        quiet_reads: quiet_read_files,
    } = partition_host_repos(h, visible_files, focused_root, ctx.s.filter, ctx.now);

    if primary_repos.is_empty() {
        return hud::build_empty_filter_state(ctx.stage_h, pal);
    }

    let file_by_path: HashMap<&str, &FileNode> = visible_files
        .iter()
        .map(|f| (f.path.as_str(), *f))
        .collect();
    let agent_by_id: HashMap<&str, &AgentInfo> =
        h.agents.iter().map(|a| (a.id.as_str(), a)).collect();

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

    let dock_budget = hud::compute_quiet_dock_budget(
        ctx.stage_w,
        ctx.in_all_zone,
        quiet_repos.len(),
        quiet_read_files.len(),
    );
    let top_chrome_h = if focused_root.is_some() || !unattached_agents.is_empty() {
        48.0
    } else {
        0.0
    };
    let canvas_avail_h = (ctx.stage_h - top_chrome_h - dock_budget.bottom_dock_h).max(340.0);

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
                        let (full_w, compact_w) = projection::estimate_beacon_widths(a);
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

    let (mut placed_wells, canvas_h) = projection::cached_orbital_layout(
        &h.config.id,
        &pack_inputs,
        &display_names,
        ctx.stage_w,
        canvas_avail_h,
        focused_root,
        ctx.now,
    );

    let host_id = h.config.id.clone();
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

    if focused_root.is_none() {
        for well in &mut placed_wells {
            if let Some(&[dx, dy]) = ctx
                .s
                .repo_offsets
                .get(&(host_id.clone(), well.root.clone()))
                && (dx.abs() > 0.01 || dy.abs() > 0.01)
            {
                projection::offset_well(well, dx, dy);
            }
        }
    }

    let max_well_radii = compute_max_well_radii(&placed_wells);
    let well_physics: Vec<Arc<WellPhysicsModel>> = placed_wells
        .iter()
        .zip(max_well_radii.iter().copied())
        .map(|(w, max_r)| WellPhysicsModel::from_base_well(&host_id, w, max_r, &file_by_path))
        .collect();

    if has_orb_offsets {
        projection::apply_orb_offsets(
            &mut placed_wells,
            &max_well_radii,
            &ctx.s.orb_offsets,
            &host_id,
        );
    }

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
        projection::project_wells_for_camera(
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
            ChromeResolveOpts {
                stage_w: ctx.stage_w,
                canvas_h: chrome_h,
                zoom_scale,
                cull_viewport: camera_active,
                allow_top_crest_pin: has_orb_offsets,
                in_all_zone: ctx.in_all_zone,
                has_tidy: &has_tidy_flags,
            },
        );
    }

    if let Some(drag) = active_orb_drag {
        projection::anchor_active_drag_labels(
            &mut placed_wells,
            drag,
            &file_by_path,
            render_names,
            ctx.stage_w,
            view_h,
        );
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
        let hidden_flipped = placed_wells
            .iter()
            .zip(prev_hidden.iter())
            .any(|(w, &had)| (w.hidden_labels > 0) != had);
        if hidden_flipped {
            resolve_well_chrome(
                &mut placed_wells,
                ChromeResolveOpts {
                    stage_w: ctx.stage_w,
                    canvas_h: label_h,
                    zoom_scale,
                    cull_viewport: camera_active,
                    allow_top_crest_pin: has_orb_offsets,
                    in_all_zone: ctx.in_all_zone,
                    has_tidy: &has_tidy_flags,
                },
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

    let cull = ViewCull {
        in_all_zone: ctx.in_all_zone,
        stage_w: ctx.stage_w,
        view_h,
    };
    let allow_well_drag =
        !ctx.in_all_zone && focused_root.is_none() && (0.85..=1.05).contains(&zoom_scale);

    let mut canvas = el()
        .key(format!("orbital-canvas-{host_id}"))
        .w(ctx.stage_w)
        .h(view_h);

    // Layer 1: Repo Gravity Wells + Floating Crests
    for (well, bucket) in placed_wells.iter().zip(primary_repos.iter()) {
        if !cull.in_view(well.cx, well.cy, well.radius + 80.0) {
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

    // Layer 2a & 2b: Clone Chords + Agent Energy Tethers
    canvas = chords::add_clone_chords_layer(
        canvas,
        ctx,
        &host_id,
        &placed_wells,
        &file_by_path,
        zoom_scale,
        &cull,
    );
    canvas = chords::add_agent_tethers_layer(
        canvas,
        chords::AgentTethersInput {
            ctx,
            host_id: &host_id,
            placed_wells: &placed_wells,
            primary_repos: &primary_repos,
            file_by_path: &file_by_path,
            agent_by_id: &agent_by_id,
            has_active_orb_drag: active_orb_drag.is_some(),
            cull: &cull,
        },
    );

    // Layers 3..6: Orbs, Nameplates, Orbiting Beacons, Promoted Nameplates
    canvas = entities::add_orbs_beacons_and_plates(
        canvas,
        entities::EntityLayersInput {
            ctx,
            host: h,
            placed_wells: &placed_wells,
            well_physics: &well_physics,
            file_by_path: &file_by_path,
            agent_by_id: &agent_by_id,
            render_names,
            focused_root,
            cull: &cull,
        },
    );

    let mut page = col()
        .key(format!("stage-page-{host_id}"))
        .w_full()
        .h_full()
        .mount_whole();
    if focused_root.is_some() || !unattached_agents.is_empty() {
        page = page.child(hud::build_top_strip(
            ctx,
            h,
            focused_root,
            &unattached_agents,
        ));
    }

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
        let zoom_hud = hud::build_zoom_controls(pal, scale_pct, dirty);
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
        page = page.child(hud::build_quiet_dock(
            ctx,
            h,
            &quiet_repos,
            quiet_read_files,
            dock_budget,
        ));
    }

    page
}
