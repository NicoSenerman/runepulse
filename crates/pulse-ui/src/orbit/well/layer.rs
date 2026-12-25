use pulse_protocol::AgentStatus;
use rune::tok::motion;
use rune::{Color, Cursor, Drag, El, Spring, Tx, el, row, text};

use crate::format::{middle_truncate, repo_matched_id};
use crate::orbit::chrome::CrestMode;
use crate::orbit::layout::{PlacedRepoWell, PlacedSector};
use crate::orbit::metrics::{action_heat_rgb, compute_heat, is_bloated_alarm};
use crate::shaders::RepoMembraneUniforms;
use crate::state::selectors::RepoBucket;
use crate::state::{AppState, HostRuntime};
use crate::theme::{
    Palette, TYPE_FILE, TYPE_HUD_BOLD, TYPE_MICRO, TYPE_MONO, TYPE_MONO_NUM, TYPE_REPO,
    rgb_to_color,
};
use crate::views::stage::StageRenderCtx;
use crate::widgets::status_dot;

use super::drag::apply_repo_drag;
use super::{CREST_TILT_SPRING, JELLY_SCALE_SPRING, WellDragFeel};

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
        if is_bloated_alarm(f) {
            bloated_count += 1;
            if let Some(lc) = f.line_count {
                max_lines = max_lines.max(lc);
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

    let feel = WellDragFeel::for_repo(ctx.s, &host_id, &root_owned, ctx.now, ctx.reduced_motion);
    let reduced_motion = ctx.reduced_motion;

    let pad = 22.0;
    let dia = (well.radius + pad) * 2.0;
    let mut well_bg = el()
        .key(format!("well-{}-{}", h.config.id, well.root))
        .absolute(well.cx - well.radius - pad, well.cy - well.radius - pad)
        .size(dia, dia)
        .radius(dia * 0.5)
        .paint_order(-10 + feel.z_lift)
        .frame_motion(feel.well_spring)
        .scale(feel.lift_scale)
        .scale_motion(JELLY_SCALE_SPRING)
        .fill(Color::TRANSPARENT)
        .shader(
            RepoMembraneUniforms {
                heat: max_heat,
                active: has_fresh,
                blocked: any_blocked,
                grabbed: feel.grabbed,
                stretch: feel.stretch,
                tint_rgb: hottest_rgb,
                animate: ctx.animate_gpu && has_fresh,
            }
            .build(pal),
        );
    if allow_well_drag {
        let hid_drag = host_id.clone();
        let rp_drag = root_owned.clone();
        well_bg = well_bg
            .cursor(if feel.grabbed {
                Cursor::Grabbing
            } else {
                Cursor::Grab
            })
            .on_drag(move |st: &mut AppState, d: &mut Drag, tx: &mut Tx| {
                apply_repo_drag(st, &hid_drag, &rp_drag, reduced_motion, d, tx);
            });
    }

    let crest_mode = well.crest_mode;
    let is_overview = crest_mode == CrestMode::Overview;
    let is_compact = crest_mode == CrestMode::Compact;

    let hid_focus = host_id.clone();
    let rp_focus = root_owned.clone();
    let mut crest = row()
        .key(format!("crest-{host_id}-{root_owned}"))
        .items_center()
        .gap(if is_overview {
            6.0
        } else if is_compact {
            6.5
        } else {
            8.0
        })
        .px(if is_overview {
            8.0
        } else if is_compact {
            8.5
        } else {
            10.0
        })
        .py(if is_overview {
            3.5
        } else if is_compact {
            4.0
        } else {
            5.0
        })
        .radius(pal.radii.pill)
        .fill(pal.tint(pal.surface, if pal.dark { 0.96 } else { 0.98 }))
        .border(
            1.0,
            if feel.grabbed {
                pal.accent
            } else if any_blocked {
                pal.tint(pal.blocked_yellow, 0.72)
            } else {
                pal.tint(hottest_col, if max_heat > 0.55 { 0.48 } else { 0.28 })
            },
        );
    if !ctx.in_all_zone && !is_focused && !is_overview {
        let hid_crest_drag = host_id.clone();
        let rp_crest_drag = root_owned.clone();
        crest = crest
            .cursor(if feel.grabbed {
                Cursor::Grabbing
            } else {
                Cursor::Grab
            })
            .on_drag(move |st: &mut AppState, d: &mut Drag, tx: &mut Tx| {
                apply_repo_drag(st, &hid_crest_drag, &rp_crest_drag, reduced_motion, d, tx);
            })
            .child(text("⋮⋮").font(TYPE_MICRO).color(if feel.grabbed {
                pal.accent
            } else {
                pal.tint(pal.fg_dim, 0.72)
            }));
    }
    let name_cap = if is_overview || is_compact { 18 } else { 22 };
    let name_font = if is_overview {
        TYPE_HUD_BOLD
    } else if is_compact {
        TYPE_FILE
    } else {
        TYPE_REPO
    };
    if is_overview {
        crest = crest
            .hover_fill(pal.surface_elevated)
            .press_scale(0.97)
            .motion(motion::SNAP)
            .on_press(move |st: &mut AppState, tx: &mut Tx| {
                if is_focused {
                    st.clear_focused_repo(tx);
                } else {
                    st.focus_repo(hid_focus.clone(), rp_focus.clone(), tx);
                }
            })
            .child(status_dot(6.0, hottest_col))
            .child(
                text(middle_truncate(&repo_name, name_cap))
                    .font(name_font)
                    .color(pal.fg),
            );
    } else {
        crest = crest.child(
            row()
                .items_center()
                .gap(7.0)
                .px(3.0)
                .py(1.0)
                .radius(pal.radii.control)
                .hover_fill(pal.tint(pal.surface_alt, 0.85))
                .press_scale(0.97)
                .motion(motion::SNAP)
                .on_press(move |st: &mut AppState, tx: &mut Tx| {
                    if is_focused {
                        st.clear_focused_repo(tx);
                    } else {
                        st.focus_repo(hid_focus.clone(), rp_focus.clone(), tx);
                    }
                })
                .child(status_dot(7.0, hottest_col))
                .child(
                    text(middle_truncate(&repo_name, name_cap))
                        .font(name_font)
                        .color(pal.fg),
                ),
        );
    }
    if pal.radii.pill > 0.0 {
        crest = crest.continuous_corners();
    }

    let show_branch = crest_mode == CrestMode::Full && !branch.is_empty() && well.radius >= 165.0;
    if show_branch {
        let sb = if branch.chars().count() > 16 {
            format!("{}…", branch.chars().take(15).collect::<String>())
        } else {
            branch.to_string()
        };
        crest = crest.child(text(format!("⎇ {sb}")).font(TYPE_MONO).color(pal.muted));
    }
    if !bucket.mutations.is_empty() {
        let cnt_txt = if is_overview {
            format!("{}", bucket.mutations.len())
        } else {
            format!("{} edited", bucket.mutations.len())
        };
        crest = crest.child(text(cnt_txt).font(TYPE_MONO).color(pal.fg_dim));
    } else if !bucket.reads.is_empty() {
        let cnt_txt = if is_overview {
            format!("{}r", bucket.reads.len())
        } else {
            format!("{} read", bucket.reads.len())
        };
        crest = crest.child(text(cnt_txt).font(TYPE_MONO).color(pal.read_cyan));
    }
    if bloated_count > 0 {
        let bloat_txt = if crest_mode == CrestMode::Full {
            format!("▲ {bloated_count} >400L")
        } else {
            format!("▲ {bloated_count}")
        };
        crest = crest.child(
            text(bloat_txt)
                .font(TYPE_MONO_NUM)
                .color(pal.bloat_color(max_lines)),
        );
    }
    if !is_overview && well.hidden_labels > 0 {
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
                        st.focus_repo(hid_more.clone(), rp_more.clone(), tx);
                    }
                })
                .child(
                    text(if is_compact {
                        format!("+{}", well.hidden_labels)
                    } else {
                        format!("+{} more", well.hidden_labels)
                    })
                    .font(TYPE_MONO)
                    .color(pal.fg_dim),
                ),
        );
    }
    if !is_overview
        && let Some(&(bulk_count, bulk_ts)) = h.bulk_notices.get(&well.root)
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
    let has_repo_orb_offsets = !ctx.in_all_zone
        && well.orbs.iter().any(|o| {
            ctx.s
                .orb_offsets
                .contains_key(&(host_id.clone(), o.path.clone()))
        });
    if has_repo_orb_offsets {
        let hid_tidy = host_id.clone();
        let rp_tidy = root_owned.clone();
        crest = crest.child(
            row()
                .key(format!("tidy-btn-{host_id}-{root_owned}"))
                .px(6.5)
                .py(2.0)
                .radius(pal.radii.control)
                .fill(pal.tint(pal.search_violet, 0.16))
                .border(1.0, pal.tint(pal.search_violet, 0.50))
                .hover_fill(pal.tint(pal.search_violet, 0.28))
                .press_scale(0.96)
                .motion(motion::SNAP)
                .on_press(move |st: &mut AppState, tx: &mut Tx| {
                    st.reset_repo_orb_offsets(&hid_tidy, &rp_tidy, tx);
                })
                .child(text("↺ Tidy").font(TYPE_MONO).color(pal.search_violet)),
        );
    }
    if !is_overview {
        let mut tree_btn = row()
            .key(format!("tree-btn-{host_id}-{root_owned}"))
            .px(if is_compact { 5.5 } else { 7.0 })
            .py(2.0)
            .radius(pal.radii.control)
            .fill(pal.tint(pal.surface_alt, if pal.dark { 0.65 } else { 0.78 }))
            .border(1.0, pal.panel_outline)
            .hover_fill(pal.surface_elevated)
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
            .child(
                text(if is_compact { "↗" } else { "Tree ↗" })
                    .font(TYPE_MONO)
                    .color(pal.fg_dim),
            );
        if ctx.inspected_id != Some(repo_mid.as_str()) {
            tree_btn = tree_btn
                .matched(repo_mid)
                .matched_in_place()
                .matched_motion(motion::MORPH);
        }
        crest = crest.child(tree_btn);
    }

    let crest_wrap = el()
        .key(format!("crest-wrap-{host_id}-{root_owned}"))
        .absolute(well.crest_x, well.crest_y)
        .w(well.crest_w)
        .paint_order(15 + feel.z_lift)
        .frame_motion(feel.well_spring)
        .rotate(feel.crest_tilt)
        .rotate_motion(CREST_TILT_SPRING)
        .center()
        .child(crest);

    let mut out = canvas.child(well_bg).child(crest_wrap);
    for (idx, sec) in well.sectors.iter().enumerate() {
        out = out.child(build_sector_tick(
            &host_id,
            &root_owned,
            idx,
            sec,
            feel.well_spring,
            feel.z_lift,
            pal,
        ));
    }
    out
}

fn build_sector_tick(
    host_id: &str,
    repo_root: &str,
    idx: usize,
    sec: &PlacedSector,
    frame_spring: Spring,
    z_lift: i16,
    pal: &Palette,
) -> El {
    el().key(format!("sec-{host_id}-{repo_root}-{idx}"))
        .absolute(sec.x - sec.w * 0.5, sec.y - 8.0)
        .w(sec.w)
        .paint_order(-5 + z_lift)
        .frame_motion(frame_spring)
        .center()
        .child(text(&sec.display).font(TYPE_MICRO).color(if sec.is_sprawl {
            pal.tint(pal.edit_amber, 0.85)
        } else {
            pal.tint(pal.muted, 0.55)
        }))
}
