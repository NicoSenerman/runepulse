use rune::tok::motion;
use rune::{El, Tx, col, el, row, text};

use crate::format::{format_compact_age, format_lines_compact, middle_truncate};
use crate::state::{AppState, ExplorerFileMeta, RefactoredKind};
use crate::theme::{Palette, TYPE_HUD_BOLD, TYPE_MICRO, TYPE_MONO_NUM};
use crate::widgets::status_dot;

use super::super::mini_chip;

pub(super) fn explorer_file_card(
    prefix: &'static str,
    m: &ExplorerFileMeta,
    selected: bool,
    pal: &Palette,
    now: u64,
) -> El {
    let accent = if m.has_critical_signal() {
        pal.delete_coral
    } else if m.clone_count > 0 {
        pal.search_violet
    } else if m.refactored.is_some() && !m.is_candidate {
        pal.create_green
    } else if m.is_doc {
        pal.read_cyan
    } else if let Some(act) = m.last_action {
        pal.action_color(act)
    } else {
        pal.edit_amber
    };

    let mut top = row().w_full().items_center().gap(6.0).min_w(0.0);
    top = top
        .child(status_dot(6.0, accent))
        .child(
            text(middle_truncate(&m.name, 26))
                .font(TYPE_HUD_BOLD)
                .color(pal.fg),
        )
        .child(el().grow(1.0));

    if let Some(lc) = m.line_count {
        top = top.child(
            text(format_lines_compact(lc))
                .font(TYPE_MONO_NUM)
                .color(if m.is_doc {
                    pal.fg_dim
                } else {
                    pal.bloat_color(lc)
                }),
        );
    }
    if let Some(ts) = m.last_touched_ms {
        top = top.child(
            text(format_compact_age(ts, now))
                .font(TYPE_MICRO)
                .color(pal.muted),
        );
    }

    let mut sub = row().w_full().items_center().gap(6.0).min_w(0.0);
    let folder_lbl = if m.folder.is_empty() {
        "./".to_string()
    } else {
        middle_truncate(&m.folder, 26)
    };
    sub = sub
        .child(text(folder_lbl).font(TYPE_MICRO).color(pal.muted))
        .child(el().grow(1.0));

    if m.lines_added > 0 {
        sub = sub.child(
            text(format!("+{}", m.lines_added))
                .font(TYPE_MICRO)
                .color(pal.create_green),
        );
    }
    if m.lines_removed > 0 {
        sub = sub.child(
            text(format!("-{}", m.lines_removed))
                .font(TYPE_MICRO)
                .color(pal.delete_coral),
        );
    }

    let mut badges = row().w_full().items_center().gap(4.0).flex_wrap();
    let mut has_badge = false;
    if m.is_doc {
        has_badge = true;
        badges = badges.child(mini_chip("DOC".into(), pal.read_cyan, pal));
    }
    if let Some(ref rf) = m.refactored {
        has_badge = true;
        match rf {
            RefactoredKind::Slimmed {
                from,
                to,
                delta,
                crossed_below,
            } => {
                let txt = if let Some(th) = crossed_below {
                    format!("✓ <{th}L  {from}L→{to}L (-{delta}L)")
                } else {
                    format!("↓ {from}L→{to}L (-{delta}L)")
                };
                badges = badges.child(mini_chip(txt, pal.create_green, pal));
            }
            RefactoredKind::Extracted { lines } => {
                badges = badges.child(mini_chip(
                    format!("✓ extracted module ({lines}L)"),
                    pal.create_green,
                    pal,
                ));
            }
            RefactoredKind::Retired { removed_lines } => {
                badges = badges.child(mini_chip(
                    format!("✓ retired (−{removed_lines}L)"),
                    pal.create_green,
                    pal,
                ));
            }
        }
    }
    if let Some(cl) = m.clones.first() {
        has_badge = true;
        let peer = cl.peer_path.rsplit('/').next().unwrap_or(&cl.peer_path);
        let txt = if cl.shared_lines > 0 {
            format!("≈ ~{}L w/ {}", cl.shared_lines, middle_truncate(peer, 18))
        } else {
            format!("≈ twin {}", middle_truncate(peer, 18))
        };
        badges = badges.child(mini_chip(txt, pal.search_violet, pal));
    } else if m.clone_count > 0 {
        has_badge = true;
        badges = badges.child(mini_chip(
            format!("≈ {} clone(s)", m.clone_count),
            pal.search_violet,
            pal,
        ));
    }
    if m.signals.secret_leak_line.is_some() {
        has_badge = true;
        badges = badges.child(mini_chip("KEY!".into(), pal.delete_coral, pal));
    }
    if m.signals.test_skips_added > 0 {
        has_badge = true;
        badges = badges.child(mini_chip(
            format!("SKIP +{}", m.signals.test_skips_added),
            pal.delete_coral,
            pal,
        ));
    }
    if m.signals.test_assertions_dropped > 0 {
        has_badge = true;
        badges = badges.child(mini_chip(
            format!("−TST {}", m.signals.test_assertions_dropped),
            pal.delete_coral,
            pal,
        ));
    }
    if m.signals.stub_count > 0 {
        has_badge = true;
        badges = badges.child(mini_chip(
            format!("STUB +{}", m.signals.stub_count),
            pal.delete_coral,
            pal,
        ));
    }
    if m.signals.gutted_pct > 0 {
        has_badge = true;
        badges = badges.child(mini_chip(
            format!("GUT -{}%", m.signals.gutted_pct),
            pal.delete_coral,
            pal,
        ));
    }
    if m.signals.oscillating {
        has_badge = true;
        badges = badges.child(mini_chip("↺ A→B→A".into(), pal.blocked_yellow, pal));
    }
    if m.thrash_score >= 50 {
        has_badge = true;
        badges = badges.child(mini_chip("⚡ thrash".into(), pal.blocked_yellow, pal));
    }
    if m.signals.escape_delta > 0 {
        has_badge = true;
        badges = badges.child(mini_chip(
            format!("ESC +{}", m.signals.escape_delta),
            pal.blocked_yellow,
            pal,
        ));
    }

    let rel_click = m.rel_path.clone();
    let mut card = col()
        .key(format!("exp-card-{prefix}-{}", m.rel_path))
        .w_full()
        .px(9.0)
        .py(7.0)
        .gap(3.0)
        .radius(pal.radii.control)
        .fill(if selected {
            pal.tint(accent, 0.16)
        } else {
            pal.surface_alt
        })
        .border(
            1.0,
            if selected {
                pal.tint(accent, 0.62)
            } else {
                pal.panel_outline
            },
        )
        .hover_fill(pal.surface_elevated)
        .press_scale(0.99)
        .motion(motion::SNAP)
        .on_press(move |st: &mut AppState, tx: &mut Tx| {
            st.select_folder_file_by_rel(&rel_click, Some(tx));
        })
        .child(top)
        .child(sub);

    if has_badge {
        card = card.child(badges);
    }
    card
}
