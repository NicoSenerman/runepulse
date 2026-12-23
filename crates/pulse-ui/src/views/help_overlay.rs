use rune::{Color, El, ScrollSpec, Transition, col, el, row, text};

use crate::state::AppState;
use crate::theme::{
    Palette, TYPE_HUD, TYPE_HUD_BOLD, TYPE_MICRO, TYPE_MONO, TYPE_MONO_NUM, TYPE_REPO,
};
use crate::widgets::{glass_panel, hairline, modal_scrim, status_dot};

pub fn build_help_overlay(_s: &AppState, pal: &Palette, effective_vp: [f32; 2]) -> El {
    let card_w = (effective_vp[0] - 40.0).clamp(320.0, 820.0);
    let max_body_h = (effective_vp[1] - 120.0).clamp(240.0, 760.0);
    let two_col = card_w >= 660.0;

    let c_action = signal_card(
        pal.edit_amber,
        "Action & Growth Velocity",
        &[
            (pal.edit_amber, "Edit", true),
            (pal.create_green, "New", true),
            (pal.delete_coral, "Del", true),
            (pal.read_cyan, "Read", true),
        ],
        "Warm outer arc shows rapid session growth. ↑ marks files that crossed 400L or 800L.",
        pal,
    );
    let c_mass = signal_card(
        pal.delete_coral,
        "Line Mass & Collisions",
        &[
            (pal.edit_amber, "1 ring · 400L+", true),
            (pal.delete_coral, "2 rings · 800L+", true),
            (pal.blocked_yellow, "⚡2 collision", false),
        ],
        "Orb area scales with line count. Dashed outer rim warns when 2+ agents edit the same file.",
        pal,
    );
    let c_chords = signal_card(
        pal.search_violet,
        "Duplicates & Agent Beams",
        &[
            (pal.search_violet, "≈ Duplicate code", false),
            (pal.read_cyan, "— Agent beam", false),
            (pal.delete_coral, "Stutter = loop", false),
        ],
        "Dotted violet chord links files sharing copied code. Drag any orb to organize — violet clone bonds reel twins in like rubber bands.",
        pal,
    );
    let c_thrash = signal_card(
        pal.blocked_yellow,
        "Session Alarm Badges",
        &[
            (pal.delete_coral, "KEY!", false),
            (pal.delete_coral, "SKIP / −TST", false),
            (pal.delete_coral, "GUT / STUB", false),
            (pal.blocked_yellow, "ESC", false),
            (pal.blocked_yellow, "↺ Revert loop", false),
        ],
        "Leaked secret · skipped/dropped tests · gutted file or placeholders · lint/type escapes · ↺ oscillating edits.",
        pal,
    );

    let orbit_grid = if two_col {
        col()
            .w_full()
            .gap(8.0)
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .child(c_action.grow(1.0).min_w(0.0))
                    .child(c_mass.grow(1.0).min_w(0.0)),
            )
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .child(c_chords.grow(1.0).min_w(0.0))
                    .child(c_thrash.grow(1.0).min_w(0.0)),
            )
    } else {
        col()
            .w_full()
            .gap(8.0)
            .child(c_action)
            .child(c_mass)
            .child(c_chords)
            .child(c_thrash)
    };

    let visual_section = col()
        .w_full()
        .gap(8.0)
        .child(text("READING THE ORBIT").font(TYPE_MICRO).color(pal.accent))
        .child(orbit_grid);

    let left_keys = col()
        .w_full()
        .gap(8.0)
        .child(key_pair(
            &["Esc"],
            "Close guide, inspector, focus, or filter",
            pal,
        ))
        .child(key_pair(
            &["1-9", "*"],
            "Switch configured host · All hosts",
            pal,
        ))
        .child(key_pair(
            &["Tab", "W", "M"],
            "Orbit ↔ Agents · Spotlight · caught up",
            pal,
        ))
        .child(key_pair(
            &["+", "-", "0"],
            "Zoom in/out · reset zoom & repo positions",
            pal,
        ));

    let right_keys = col()
        .w_full()
        .gap(8.0)
        .child(key_pair(
            &["E", "L", "A", "B"],
            "Edits · 400L+ · All · jump to blocked agent",
            pal,
        ))
        .child(key_pair(
            &["Space", "F", "D"],
            "Freeze feed · Split ↔ Full · diff base",
            pal,
        ))
        .child(key_pair(
            &["Z", "H", "C"],
            "Open in Editor · Focus terminal · Copy Nudge",
            pal,
        ))
        .child(key_pair(
            &["V", "T", "?", "Q"],
            "Monokai variant · Dark/Light · guide · quit",
            pal,
        ));

    let keys_grid = if two_col {
        row()
            .w_full()
            .items_start()
            .gap(16.0)
            .child(left_keys.grow(1.0).min_w(0.0))
            .child(right_keys.grow(1.0).min_w(0.0))
    } else {
        col().w_full().gap(7.0).child(left_keys).child(right_keys)
    };

    let mut key_hdr = row().w_full().items_center().child(
        text("KEYBOARD SHORTCUTS")
            .font(TYPE_MICRO)
            .color(pal.accent),
    );
    if two_col {
        key_hdr = key_hdr.child(el().grow(1.0)).child(
            text("Scroll zooms · drag space to pan · drag ⋮⋮ header to move repo")
                .font(TYPE_MICRO)
                .color(pal.muted),
        );
    }
    let key_section = col().w_full().gap(8.0).child(key_hdr).child(keys_grid);

    let mut title_group = row()
        .items_center()
        .gap(10.0)
        .min_w(0.0)
        .child(text("RUNEPULSE GUIDE").font(TYPE_REPO).color(pal.fg));
    if card_w >= 500.0 {
        title_group = title_group.child(
            text("Live architectural telemetry")
                .font(TYPE_MONO)
                .color(pal.muted),
        );
    }
    let header = row()
        .w_full()
        .items_center()
        .px(20.0)
        .py(14.0)
        .fill(pal.surface_alt)
        .child(title_group)
        .child(el().grow(1.0))
        .child(
            row()
                .px(9.0)
                .py(4.0)
                .radius(pal.radii.control)
                .fill(pal.surface)
                .border(1.0, pal.panel_outline)
                .hover_fill(pal.surface_elevated)
                .on_press(|st: &mut AppState| st.help_open = false)
                .child(text("✕ Esc").font(TYPE_MONO).color(pal.fg_dim)),
        );

    let body = col()
        .w_full()
        .max_h(max_body_h)
        .scroll(ScrollSpec::default())
        .px(20.0)
        .py(16.0)
        .gap(16.0)
        .child(visual_section)
        .child(hairline(pal))
        .child(key_section);

    let card_inner = col()
        .key("help-overlay-card")
        .w(card_w)
        .on_press(|_: &mut AppState| {})
        .child(header)
        .child(hairline(pal))
        .child(body);

    let card = glass_panel(card_inner, pal, pal.radii.panel)
        .clip_rounded(pal.radii.panel)
        .transition(Transition::scale(0.96).combined(Transition::opacity()));
    modal_scrim("help-scrim", card, pal, |st, _| st.help_open = false)
}

fn signal_card(
    dot: Color,
    title: &'static str,
    chips: &[(Color, &'static str, bool)],
    desc: &'static str,
    pal: &Palette,
) -> El {
    let mut chip_row = row().w_full().items_center().gap(5.0).flex_wrap();
    for &(color, label, show_dot) in chips {
        chip_row = chip_row.child(swatch_chip(color, label, show_dot, pal));
    }
    col()
        .w_full()
        .min_w(0.0)
        .padding(11.0)
        .gap(6.0)
        .radius(pal.radii.control)
        .fill(pal.surface_alt)
        .border(1.0, pal.border_subtle)
        .child(
            row()
                .w_full()
                .items_center()
                .gap(7.0)
                .min_w(0.0)
                .child(status_dot(7.0, dot))
                .child(
                    text(title)
                        .font(TYPE_HUD_BOLD)
                        .color(pal.fg)
                        .wrap()
                        .grow(1.0)
                        .min_w(0.0),
                ),
        )
        .child(chip_row)
        .child(text(desc).font(TYPE_HUD).color(pal.muted).wrap().w_full())
}

fn swatch_chip(color: Color, label: &'static str, show_dot: bool, pal: &Palette) -> El {
    let mut chip = row()
        .items_center()
        .gap(4.0)
        .px(6.0)
        .py(2.0)
        .radius(pal.radii.micro)
        .fill(pal.tint(color, 0.14))
        .border(1.0, pal.tint(color, 0.34));
    if show_dot {
        chip = chip.child(status_dot(5.0, color));
    }
    chip.child(text(label).font(TYPE_MONO).color(color))
}

fn key_pair(keys: &[&'static str], desc: &'static str, pal: &Palette) -> El {
    let mut cap_group = row().w(104.0).items_center().gap(4.0).flex_wrap();
    for &k in keys {
        cap_group = cap_group.child(
            row()
                .px(6.0)
                .py(2.0)
                .radius(pal.radii.keycap)
                .fill(pal.surface_alt)
                .border(1.0, pal.panel_outline)
                .child(text(k).font(TYPE_MONO_NUM).color(pal.fg)),
        );
    }
    row()
        .w_full()
        .min_w(0.0)
        .items_center()
        .gap(8.0)
        .child(cap_group)
        .child(
            text(desc)
                .font(TYPE_HUD)
                .color(pal.fg_dim)
                .wrap()
                .grow(1.0)
                .min_w(0.0),
        )
}
