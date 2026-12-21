use rune::tok::motion;
use rune::{Color, Curve, Easing, El, Shadow, Transition, Tx, col, el, row, text};

use crate::hosts::WorkerCmd;
use crate::state::AppState;
use crate::theme::{Palette, TYPE_HUD, TYPE_HUD_BOLD, TYPE_MICRO, TYPE_MONO};

/// Applies Monokai Pro surface styling (top-lit specular gradient rim + inset sheen).
pub fn glass_panel(mut panel: El, pal: &Palette, radius: f32) -> El {
    panel = panel.radius(radius).fill(pal.surface);
    if radius > 0.0 {
        panel = panel.continuous_corners();
    }
    let (top_sheen, bottom_sheen) = if pal.dark {
        (
            pal.tint(pal.fg, 0.03),
            Color {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.06,
            },
        )
    } else {
        (
            Color {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 0.24,
            },
            Color::TRANSPARENT,
        )
    };
    let (top_rim, bottom_rim) = if pal.dark {
        (pal.tint(pal.fg, 0.18), pal.tint(pal.fg, 0.05))
    } else {
        (pal.border, pal.tint(pal.fg, 0.14))
    };
    let inset_rim = if pal.dark {
        pal.tint(pal.fg, 0.07)
    } else {
        Color {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 0.65,
        }
    };
    panel
        .gradient(top_sheen, bottom_sheen)
        .border_gradient(1.0, top_rim, bottom_rim)
        .box_shadow(Shadow {
            x: 0.0,
            y: 1.0,
            blur: 0.0,
            spread: 0.0,
            color: inset_rim,
            inset: true,
        })
}

pub fn modal_scrim(
    key: &'static str,
    card: El,
    pal: &Palette,
    on_dismiss: impl Fn(&mut AppState, &mut Tx) + 'static,
) -> El {
    el().key(key)
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .center()
        .fill(pal.scrim)
        .transition(Transition::opacity())
        .transition_motion(
            Curve::tween(0.16, Easing::EASE_OUT),
            Curve::tween(0.12, Easing::EASE_IN),
        )
        .on_press(on_dismiss)
        .child(card)
}

pub fn action_btn(
    key: &'static str,
    label: &str,
    pal: &Palette,
    on_press: impl Fn(&mut AppState, &mut Tx) + 'static,
) -> El {
    let mut b = row()
        .key(key)
        .items_center()
        .px(9.0)
        .py(4.0)
        .radius(pal.radii.control)
        .fill(pal.surface)
        .border(1.0, pal.border_subtle)
        .hover_fill(pal.surface_elevated)
        .press_scale(0.96)
        .motion(motion::SNAP)
        .on_press(on_press)
        .child(text(label).font(TYPE_HUD).color(pal.fg_dim));
    if pal.radii.control > 0.0 {
        b = b.continuous_corners();
    }
    b
}

pub fn accent_btn(
    key: &'static str,
    label: &'static str,
    accent: Color,
    pal: &Palette,
    on_press: impl Fn(&mut AppState) + 'static,
) -> El {
    let mut b = row()
        .key(key)
        .items_center()
        .px(10.0)
        .py(4.0)
        .radius(pal.radii.control)
        .fill(pal.tint(accent, 0.14))
        .border(1.0, pal.tint(accent, 0.42))
        .hover_fill(pal.tint(accent, 0.24))
        .press_scale(0.96)
        .motion(motion::SNAP)
        .on_press(on_press)
        .child(text(label).font(TYPE_HUD_BOLD).color(accent));
    if pal.radii.control > 0.0 {
        b = b.continuous_corners();
    }
    b
}

pub fn zed_btn(key: &'static str, cmd: WorkerCmd, pal: &Palette) -> El {
    accent_btn(
        key,
        "Zed (Z)",
        pal.accent_cyan,
        pal,
        move |st: &mut AppState| {
            st.send_cmd(cmd.clone());
        },
    )
}

pub fn seg_btn(
    key: &'static str,
    label: &'static str,
    active: bool,
    accent: Color,
    use_accent_tint: bool,
    pal: &Palette,
    on_press: impl Fn(&mut AppState) + 'static,
) -> El {
    let fill = if active {
        if use_accent_tint {
            pal.tint(accent, 0.16)
        } else {
            pal.surface_elevated
        }
    } else {
        Color::TRANSPARENT
    };
    let mut b = row()
        .key(key)
        .items_center()
        .px(9.0)
        .py(3.5)
        .radius(pal.radii.control)
        .fill(fill)
        .hover_fill(if active {
            fill
        } else {
            pal.tint(pal.surface_alt, 0.75)
        })
        .press_scale(0.97)
        .motion(motion::SNAP)
        .on_press(on_press)
        .child(
            text(label)
                .font(if active { TYPE_HUD_BOLD } else { TYPE_HUD })
                .color(if active { accent } else { pal.muted }),
        );
    if pal.radii.control > 0.0 {
        b = b.continuous_corners();
    }
    b
}

pub fn micro_tag(label: &'static str, color: Color, pal: &Palette) -> El {
    row()
        .px(4.5)
        .py(0.5)
        .radius(pal.radii.micro)
        .fill(pal.tint(color, 0.16))
        .child(text(label).font(TYPE_MICRO).color(color))
}

pub fn status_dot(size: f32, color: Color) -> El {
    el().size(size, size).radius(size * 0.5).fill(color)
}

pub fn legend_dot(color: Color, label: &'static str, pal: &Palette) -> El {
    row()
        .items_center()
        .gap(4.0)
        .child(status_dot(6.0, color))
        .child(text(label).font(TYPE_MONO).color(pal.muted))
}

pub fn hairline(pal: &Palette) -> El {
    el().w_full().h(1.0).fill(pal.panel_outline)
}

pub fn empty_centered(pal: &Palette, msg: &str, height: f32) -> El {
    col()
        .w_full()
        .h(height)
        .center()
        .child(text(msg).font(TYPE_HUD).color(pal.muted))
}
