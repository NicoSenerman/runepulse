use pulse_protocol::AgentStatus;
use rune::tok::motion;
use rune::{Color, Cursor, Drag, El, Phase, Transition, Tx, el, row, text};

use crate::format::{middle_truncate, repo_matched_id};
use crate::orbit::layout::{PlacedAgentBeacon, PlacedOrb, PlacedRepoWell, PlacedSector};
use crate::orbit::metrics::{BLOAT_WARN_LINES, action_heat_rgb, compute_heat};
use crate::shaders::{AgentTetherUniforms, CurveMode, RepoMembraneUniforms};
use crate::state::selectors::RepoBucket;
use crate::state::{AppState, HostRuntime};
use crate::theme::{Palette, TYPE_MICRO, TYPE_MONO, TYPE_MONO_NUM, TYPE_REPO, rgb_to_color};
use crate::views::stage::StageRenderCtx;
use crate::widgets::status_dot;

pub fn add_repo_well_layer(
    canvas: El,
    ctx: StageRenderCtx<'_>,
    h: &HostRuntime,
    well: &PlacedRepoWell,
    bucket: &RepoBucket<'_>,
    is_focused: bool,
    allow_well_drag: bool,
) -> El {
    let pal = ctx.pal;
    let repo_name = bucket.repo_info.map(|r| r.name.clone()).unwrap_or_else(|| {
        well.root
            .rsplit('/')
            .next()
            .unwrap_or(&well.root)
            .to_string()
    });
    let branch = bucket
        .repo_info
        .and_then(|r| r.branch.as_deref())
        .unwrap_or("");

    let mut max_heat: f32 = 0.0;
    let mut hottest_rgb = pal.cyan_rgb;
    let mut bloated_count = 0usize;
    let mut max_lines = 0u32;
    let mut has_fresh = false;
    for f in bucket.mutations.iter().chain(bucket.reads.iter()) {
        let hm = compute_heat(f, ctx.now);
        if hm.heat >= max_heat {
            max_heat = hm.heat;
            hottest_rgb = action_heat_rgb(f, hm.heat, pal);
        }
        if hm.freshness > 0.01 {
            has_fresh = true;
        }
        if let Some(lc) = f.line_count {
            max_lines = max_lines.max(lc);
            if lc >= BLOAT_WARN_LINES {
                bloated_count += 1;
            }
        }
    }
    let hottest_col = rgb_to_color(hottest_rgb);
    let any_blocked = bucket
        .agents
        .iter()
        .any(|a| a.status == AgentStatus::Blocked);

    let host_id = h.config.id.clone();
    let root_owned = well.root.clone();
    let repo_mid = repo_matched_id(&host_id, &root_owned);

    let pad = 10.0;
    let dia = (well.radius + pad) * 2.0;
    let mut well_bg = el()
        .key(format!("well-{}-{}", h.config.id, well.root))
        .absolute(well.cx - well.radius - pad, well.cy - well.radius - pad)
        .size(dia, dia)
        .radius(dia * 0.5)
        .paint_order(-10)
        .frame_motion(motion::SNAP)
        .fill(Color::TRANSPARENT)
        .shader(
            RepoMembraneUniforms {
                heat: max_heat,
                active: has_fresh,
                blocked: any_blocked,
                tint_rgb: hottest_rgb,
                animate: ctx.animate_gpu && has_fresh,
            }
            .build(pal),
        );
    if allow_well_drag {
        let hid_drag = host_id.clone();
        let rp_drag = root_owned.clone();
        well_bg = well_bg.cursor(Cursor::Grab).on_drag(
            move |st: &mut AppState, d: &mut Drag, tx: &mut Tx| {
                apply_repo_drag(st, &hid_drag, &rp_drag, d, tx);
            },
        );
    }

    let hid_focus = host_id.clone();
    let rp_focus = root_owned.clone();
    let hid_crest_drag = host_id.clone();
    let rp_crest_drag = root_owned.clone();
    let mut crest = row()
        .key(format!("crest-{host_id}-{root_owned}"))
        .items_center()
        .gap(8.0)
        .px(10.0)
        .py(5.0)
        .radius(pal.radii.pill)
        .cursor(Cursor::Grab)
        .on_drag(move |st: &mut AppState, d: &mut Drag, tx: &mut Tx| {
            apply_repo_drag(st, &hid_crest_drag, &rp_crest_drag, d, tx);
        })
        .fill(pal.tint(pal.bg, if pal.dark { 0.92 } else { 0.96 }))
        .border(
            1.0,
            if any_blocked {
                pal.tint(pal.blocked_yellow, 0.72)
            } else {
                pal.tint(hottest_col, if max_heat > 0.55 { 0.45 } else { 0.25 })
            },
        )
        .child(text("⋮⋮").font(TYPE_MICRO).color(pal.tint(pal.muted, 0.55)))
        .child(
            row()
                .items_center()
                .gap(7.0)
                .px(3.0)
                .py(1.0)
                .radius(pal.radii.control)
                .hover_fill(pal.tint(pal.surface_alt, 0.85))
                .press_scale(0.97)
                .motion(motion::SNAP)
                .on_press(move |st: &mut AppState| {
                    if is_focused {
                        st.focused_repo = None;
                    } else {
                        st.focused_repo = Some((hid_focus.clone(), rp_focus.clone()));
                    }
                })
                .child(status_dot(7.0, hottest_col))
                .child(
                    text(middle_truncate(&repo_name, 22))
                        .font(TYPE_REPO)
                        .color(pal.fg),
                ),
        );
    if pal.radii.pill > 0.0 {
        crest = crest.continuous_corners();
    }

    let show_branch = !branch.is_empty() && well.radius >= 165.0;
    if show_branch {
        let sb = if branch.chars().count() > 16 {
            format!("{}…", branch.chars().take(15).collect::<String>())
        } else {
            branch.to_string()
        };
        crest = crest.child(text(format!("/{sb}")).font(TYPE_MONO).color(pal.muted));
    }
    if !bucket.mutations.is_empty() {
        crest = crest.child(
            text(format!("{} edited", bucket.mutations.len()))
                .font(TYPE_MONO)
                .color(pal.fg_dim),
        );
    } else if !bucket.reads.is_empty() {
        crest = crest.child(
            text(format!("{} read", bucket.reads.len()))
                .font(TYPE_MONO)
                .color(pal.read_cyan),
        );
    }
    if bloated_count > 0 {
        crest = crest.child(
            text(format!("▲ {bloated_count} >400L"))
                .font(TYPE_MONO_NUM)
                .color(pal.bloat_color(max_lines)),
        );
    }
    if well.hidden_labels > 0 {
        let hid_more = host_id.clone();
        let rp_more = root_owned.clone();
        let mid_more = repo_mid.clone();
        crest = crest.child(
            row()
                .key(format!("more-btn-{host_id}-{root_owned}"))
                .px(6.0)
                .py(1.5)
                .radius(pal.radii.control)
                .fill(pal.tint(pal.surface_alt, 0.72))
                .hover_fill(pal.surface_elevated)
                .press_scale(0.96)
                .motion(motion::SNAP)
                .on_press(move |st: &mut AppState, tx: &mut Tx| {
                    if is_focused {
                        st.open_folder_inspector(
                            hid_more.clone(),
                            rp_more.clone(),
                            mid_more.clone(),
                            tx,
                        );
                    } else {
                        st.focused_repo = Some((hid_more.clone(), rp_more.clone()));
                    }
                })
                .child(
                    text(format!("+{} more", well.hidden_labels))
                        .font(TYPE_MONO)
                        .color(pal.fg_dim),
                ),
        );
    }
    if let Some(&(bulk_count, bulk_ts)) = h.bulk_notices.get(&well.root)
        && ctx.now.saturating_sub(bulk_ts) <= 20_000
    {
        crest = crest.child(
            row()
                .px(6.0)
                .py(1.5)
                .radius(pal.radii.control)
                .fill(pal.tint(pal.blocked_yellow, 0.16))
                .child(
                    text(format!("⚡ {bulk_count} bulk"))
                        .font(TYPE_MONO)
                        .color(pal.blocked_yellow),
                ),
        );
    }
    let mut tree_btn = row()
        .key(format!("tree-btn-{host_id}-{root_owned}"))
        .px(7.0)
        .py(2.0)
        .radius(pal.radii.control)
        .fill(Color::TRANSPARENT)
        .hover_fill(pal.surface_alt)
        .press_scale(0.96)
        .motion(motion::SNAP)
        .on_press({
            let hid = host_id.clone();
            let rp = root_owned.clone();
            let mid = repo_mid.clone();
            move |st: &mut AppState, tx: &mut Tx| {
                st.open_folder_inspector(hid.clone(), rp.clone(), mid.clone(), tx);
            }
        })
        .child(text("Tree ↗").font(TYPE_MONO).color(pal.muted));
    if ctx.inspected_id != Some(repo_mid.as_str()) {
        tree_btn = tree_btn
            .matched(repo_mid)
            .matched_in_place()
            .matched_motion(motion::MORPH);
    }
    crest = crest.child(tree_btn);

    let crest_wrap = el()
        .key(format!("crest-wrap-{host_id}-{root_owned}"))
        .absolute(well.crest_x, well.crest_y)
        .w(well.crest_w)
        .paint_order(15)
        .frame_motion(motion::SNAP)
        .center()
        .child(crest);

    let mut out = canvas.child(well_bg).child(crest_wrap);
    for (idx, sec) in well.sectors.iter().enumerate() {
        out = out.child(build_sector_tick(&host_id, &root_owned, idx, sec, pal));
    }
    out
}

fn build_sector_tick(
    host_id: &str,
    repo_root: &str,
    idx: usize,
    sec: &PlacedSector,
    pal: &Palette,
) -> El {
    el().key(format!("sec-{host_id}-{repo_root}-{idx}"))
        .absolute(sec.x - sec.w * 0.5, sec.y - 8.0)
        .w(sec.w)
        .paint_order(-5)
        .frame_motion(motion::SNAP)
        .center()
        .child(text(&sec.display).font(TYPE_MICRO).color(if sec.is_sprawl {
            pal.tint(pal.edit_amber, 0.85)
        } else {
            pal.tint(pal.muted, 0.55)
        }))
}

#[allow(clippy::too_many_arguments)]
pub fn build_agent_tether(
    host_id: &str,
    agent_id: &str,
    beacon: &PlacedAgentBeacon,
    target: &PlacedOrb,
    well: &PlacedRepoWell,
    rgb: [f32; 3],
    intensity: f32,
    animated: bool,
    mode: CurveMode,
) -> El {
    let mid_x = (beacon.x + target.cx) * 0.5;
    let mid_y = (beacon.y + target.cy) * 0.5;
    let ctrl_x = mid_x + (well.cx - mid_x) * 0.28;
    let ctrl_y = mid_y + (well.cy - mid_y) * 0.28;

    let pad = 16.0;
    let min_x = beacon.x.min(target.cx).min(ctrl_x) - pad;
    let min_y = beacon.y.min(target.cy).min(ctrl_y) - pad;
    let max_x = beacon.x.max(target.cx).max(ctrl_x) + pad;
    let max_y = beacon.y.max(target.cy).max(ctrl_y) + pad;
    let w = (max_x - min_x).max(16.0);
    let h = (max_y - min_y).max(16.0);

    el().key(format!("tether-{host_id}-{agent_id}-{}", target.path))
        .absolute(min_x, min_y)
        .size(w, h)
        .paint_order(-2)
        .frame_motion(motion::SNAP)
        .fill(Color::TRANSPARENT)
        .shader(
            AgentTetherUniforms {
                p0: [(beacon.x - min_x) / w, (beacon.y - min_y) / h],
                p1: [(ctrl_x - min_x) / w, (ctrl_y - min_y) / h],
                p2: [(target.cx - min_x) / w, (target.cy - min_y) / h],
                tint_rgb: rgb,
                intensity,
                animated,
                mode,
            }
            .build(),
        )
}

pub fn build_clone_chord(
    host_id: &str,
    a: &PlacedOrb,
    b: &PlacedOrb,
    well: &PlacedRepoWell,
    rgb: [f32; 3],
    intensity: f32,
) -> El {
    let mid_x = (a.cx + b.cx) * 0.5;
    let mid_y = (a.cy + b.cy) * 0.5;
    let ctrl_x = mid_x + (well.cx - mid_x) * 0.22;
    let ctrl_y = mid_y + (well.cy - mid_y) * 0.22;

    let pad = 12.0;
    let min_x = a.cx.min(b.cx).min(ctrl_x) - pad;
    let min_y = a.cy.min(b.cy).min(ctrl_y) - pad;
    let max_x = a.cx.max(b.cx).max(ctrl_x) + pad;
    let max_y = a.cy.max(b.cy).max(ctrl_y) + pad;
    let w = (max_x - min_x).max(14.0);
    let h = (max_y - min_y).max(14.0);

    el().key(format!("clone-{host_id}-{}-{}", a.path, b.path))
        .absolute(min_x, min_y)
        .size(w, h)
        .paint_order(2)
        .frame_motion(motion::SNAP)
        .transition(Transition::opacity())
        .fill(Color::TRANSPARENT)
        .shader(
            AgentTetherUniforms {
                p0: [(a.cx - min_x) / w, (a.cy - min_y) / h],
                p1: [(ctrl_x - min_x) / w, (ctrl_y - min_y) / h],
                p2: [(b.cx - min_x) / w, (b.cy - min_y) / h],
                tint_rgb: rgb,
                intensity,
                animated: false,
                mode: CurveMode::CloneChord,
            }
            .build(),
        )
}

/// Compact midpoint violet badge on a clone chord when zoomed in or hovered.
pub fn build_clone_midpoint_pill(
    host_id: &str,
    a: &PlacedOrb,
    b: &PlacedOrb,
    well: &PlacedRepoWell,
    shared_lines: u32,
    is_stem_twin: bool,
    pal: &Palette,
) -> El {
    let mid_x = (a.cx + b.cx) * 0.5;
    let mid_y = (a.cy + b.cy) * 0.5;
    let ctrl_x = mid_x + (well.cx - mid_x) * 0.22;
    let ctrl_y = mid_y + (well.cy - mid_y) * 0.22;
    // Place badge at t=0.34 along the quadratic curve to stay clear of central orb nameplates
    let t: f32 = 0.34;
    let inv = 1.0 - t;
    let bx = inv * inv * a.cx + 2.0 * inv * t * ctrl_x + t * t * b.cx;
    let by = inv * inv * a.cy + 2.0 * inv * t * ctrl_y + t * t * b.cy;
    let label = if shared_lines > 0 {
        format!("≈ {shared_lines}L")
    } else if is_stem_twin {
        "≈ twin".to_string()
    } else {
        "≈ dup".to_string()
    };
    let pill_w = 58.0;
    let pill_h = 20.0;
    el().key(format!("clone-pill-{host_id}-{}-{}", a.path, b.path))
        .absolute(bx - pill_w * 0.5, by - pill_h * 0.5)
        .size(pill_w, pill_h)
        .paint_order(12)
        .frame_motion(motion::SNAP)
        .transition(Transition::opacity())
        .center()
        .child(
            row()
                .px(5.0)
                .py(1.5)
                .radius(pal.radii.pill)
                .fill(pal.tint(pal.bg, if pal.dark { 0.94 } else { 0.98 }))
                .border(1.0, pal.tint(pal.search_violet, 0.72))
                .child(text(label).font(TYPE_MICRO).color(pal.search_violet)),
        )
}

fn apply_repo_drag(st: &mut AppState, host_id: &str, repo_root: &str, d: &mut Drag, tx: &mut Tx) {
    let key = (host_id.to_string(), repo_root.to_string());
    match d.phase {
        Phase::Down => {
            d.data_xy = st.repo_offsets.get(&key).copied().unwrap_or([0.0, 0.0]);
        }
        Phase::Move => {
            if d.dx.hypot(d.dy) < 3.0
                && d.data_xy == st.repo_offsets.get(&key).copied().unwrap_or([0.0, 0.0])
            {
                return;
            }
            let scale = st.active_camera().scale().max(0.25);
            let next = [d.data_xy[0] + d.dx / scale, d.data_xy[1] + d.dy / scale];
            st.repo_offsets.insert(key, next);
            tx.instant();
        }
        Phase::Up => {
            if d.cancelled {
                if d.data_xy == [0.0, 0.0] {
                    st.repo_offsets.remove(&key);
                } else {
                    st.repo_offsets.insert(key, d.data_xy);
                }
                tx.instant();
            }
        }
    }
}
