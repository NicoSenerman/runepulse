use std::rc::Rc;

use rune::{El, ScrollSpec, col, row, text};
use rune_kit::diff::{Annotation, DiffView};
use rune_kit::{CodeView, Kit, Markdown};

use crate::state::{AppState, FileInspectorState, FileViewTab};
use crate::theme::{Palette, TYPE_HUD, TYPE_MONO, TYPE_REPO};

pub fn build_file_body(s: &AppState, fi: &FileInspectorState, kit: &Kit, pal: &Palette) -> El {
    if fi.loading && fi.data.is_none() {
        return col().w_full().grow(1.0).center().child(
            text("Loading from host daemon…")
                .font(TYPE_HUD)
                .color(pal.muted),
        );
    }
    if let Some(ref err) = fi.error {
        return col()
            .w_full()
            .grow(1.0)
            .center()
            .child(text(err).font(TYPE_HUD).color(pal.delete_coral));
    }
    let Some(ref data) = fi.data else {
        return col().w_full().grow(1.0);
    };

    if data.redacted {
        return col()
            .w_full()
            .grow(1.0)
            .center()
            .gap(10.0)
            .padding(32.0)
            .child(
                text("🔒 Redacted Secret File")
                    .font(TYPE_REPO)
                    .color(pal.blocked_yellow),
            )
            .child(
                text("runepulsed refuses to serve contents of .env, key, and credential files.")
                    .font(TYPE_HUD)
                    .color(pal.fg_dim),
            )
            .child(
                text(format!("Path: {}", data.path))
                    .font(TYPE_MONO)
                    .color(pal.muted),
            );
    }
    if data.binary {
        return col()
            .w_full()
            .grow(1.0)
            .center()
            .gap(8.0)
            .child(text("Binary file").font(TYPE_REPO).color(pal.fg))
            .child(
                text(format!("{} bytes — preview skipped", data.size_bytes))
                    .font(TYPE_MONO)
                    .color(pal.muted),
            );
    }
    if data.truncated {
        return col()
            .w_full()
            .grow(1.0)
            .center()
            .gap(8.0)
            .child(text("Large file (> 2 MiB)").font(TYPE_REPO).color(pal.fg))
            .child(
                text(format!(
                    "{} bytes — press Z to inspect in Zed",
                    data.size_bytes
                ))
                .font(TYPE_MONO)
                .color(pal.muted),
            );
    }

    match fi.tab {
        FileViewTab::SplitDiff | FileViewTab::UnifiedDiff if data.unified_diff.is_some() => {
            let pal_copy = *pal;
            let diff_el = DiffView::new(
                |st: &AppState| st.active_diff_state(),
                |st: &mut AppState| st.active_diff_state_mut(),
            )
            .key(format!("diff-view-{}", fi.path))
            .header_height(0.0)
            .scroll_bar(true)
            .focusable(true)
            .annotation(move |st: &AppState, anno: &Annotation| {
                let label = st
                    .active_file_inspector()
                    .and_then(|f| f.data.as_ref())
                    .and_then(|d| {
                        let idx = anno
                            .id
                            .strip_prefix("touch-")
                            .and_then(|n| n.parse::<usize>().ok())?;
                        let t = d.touches.get(idx)?;
                        Some(format!(
                            "{} · {:?} · L{}",
                            t.agent_label, t.action, t.line_start
                        ))
                    })
                    .unwrap_or_else(|| "agent touch".to_string());
                row()
                    .w_full()
                    .pl(14.0)
                    .pr(10.0)
                    .py(3.5)
                    .radius(pal_copy.radii.control)
                    .fill(pal_copy.tint(pal_copy.edit_amber, 0.16))
                    .child(text(label).font(TYPE_MONO).color(pal_copy.edit_amber))
            })
            .build(s, kit);

            let mut wrap = col().w_full().grow(1.0).min_h(0.0);
            if data.deleted {
                wrap = wrap.child(
                    row()
                        .w_full()
                        .px(14.0)
                        .py(6.0)
                        .fill(pal.tint(pal.delete_coral, 0.16))
                        .child(
                            text("Deleted file — press Z to open parent folder in Zed")
                                .font(TYPE_HUD)
                                .color(pal.delete_coral),
                        ),
                );
            }
            wrap.child(diff_el)
        }
        FileViewTab::Markdown => {
            let src = data.content.as_deref().unwrap_or("");
            col()
                .key(format!("md-scroll-{}", fi.path))
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .padding(20.0)
                .child(Markdown::new(src).build(kit))
        }
        _ => {
            let src = fi
                .content_rc
                .clone()
                .unwrap_or_else(|| Rc::from(data.content.as_deref().unwrap_or("")));
            let mut cv = CodeView::shared(src)
                .plain()
                .by_line(true)
                .selectable(true)
                .scroll_bar(true);
            if let Some(ref lang) = data.language {
                cv = cv.language(lang.as_str());
            }
            if let Some(last_touch) = data.touches.last() {
                cv = cv.active_line(Some(last_touch.line_start.saturating_sub(1) as usize));
            }
            col()
                .key(format!("code-scroll-{}", fi.path))
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(cv.build(kit))
        }
    }
}
