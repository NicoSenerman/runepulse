use rune::{Color, El, ScrollSpec, col, el, row, text};

use crate::state::{ChangedFilter, ExplorerFileMeta, RepoExplorerIndex};
use crate::theme::{Palette, TYPE_MICRO};
use crate::widgets::status_dot;

use super::empty_lens_notice;
use super::file_card::explorer_file_card;

pub(super) fn build_changed_lens(
    index: &RepoExplorerIndex,
    filter: ChangedFilter,
    query: &str,
    selected_path: Option<&str>,
    pal: &Palette,
    now: u64,
) -> El {
    let q = query.to_ascii_lowercase();
    let items: Vec<&ExplorerFileMeta> = index
        .changed
        .iter()
        .filter_map(|rel| index.by_rel.get(rel))
        .filter(|m| {
            let kind_ok = match filter {
                ChangedFilter::All => true,
                ChangedFilter::Code => !m.is_doc,
                ChangedFilter::Docs => m.is_doc,
            };
            kind_ok && (q.is_empty() || m.rel_path.to_ascii_lowercase().contains(&q))
        })
        .collect();

    if items.is_empty() {
        let title = match (q.is_empty(), filter) {
            (false, _) => "No changed files match the filter",
            (true, ChangedFilter::Docs) => "No changed docs in this repo yet",
            (true, ChangedFilter::Code) => "No changed code files in this repo yet",
            (true, ChangedFilter::All) => "No changed files in this repo yet",
        };
        return empty_lens_notice(
            title,
            "Switch to Tree to browse every folder in the repository.",
            pal,
        );
    }

    let mut list = col()
        .key("folder-changed-list")
        .w_full()
        .gap(4.0)
        .padding(8.0);
    for m in items {
        list = list.child(explorer_file_card(
            "chg",
            m,
            selected_path.is_some_and(|sp| sp == m.path),
            pal,
            now,
        ));
    }

    col()
        .grow(1.0)
        .w_full()
        .h_full()
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .child(list)
}

pub(super) fn build_refactors_lens(
    index: &RepoExplorerIndex,
    query: &str,
    selected_path: Option<&str>,
    pal: &Palette,
    now: u64,
) -> El {
    let q = query.to_ascii_lowercase();
    let matches_q =
        |m: &ExplorerFileMeta| q.is_empty() || m.rel_path.to_ascii_lowercase().contains(&q);

    let candidates: Vec<&ExplorerFileMeta> = index
        .candidates
        .iter()
        .filter_map(|rel| index.by_rel.get(rel))
        .filter(|m| matches_q(m))
        .collect();
    let refactored: Vec<&ExplorerFileMeta> = index
        .refactored
        .iter()
        .filter_map(|rel| index.by_rel.get(rel))
        .filter(|m| matches_q(m))
        .collect();

    if candidates.is_empty() && refactored.is_empty() {
        return empty_lens_notice(
            if q.is_empty() {
                "Architecture looks clean — no refactor candidates yet"
            } else {
                "No refactor items match the filter"
            },
            "Monoliths (400L+), clone twins (≈), alarms, and slimmed files appear here live.",
            pal,
        );
    }

    let mut list = col()
        .key("folder-refactors-list")
        .w_full()
        .gap(6.0)
        .padding(8.0);

    if !candidates.is_empty() {
        list = list.child(section_header(
            format!("REFACTOR CANDIDATES · {}", candidates.len()),
            pal.delete_coral,
            pal,
        ));
        for m in &candidates {
            list = list.child(explorer_file_card(
                "cand",
                m,
                selected_path.is_some_and(|sp| sp == m.path),
                pal,
                now,
            ));
        }
    }

    if !refactored.is_empty() {
        list = list.child(
            col()
                .pt(if candidates.is_empty() { 0.0 } else { 8.0 })
                .child(section_header(
                    format!("REFACTORED & SLIMMED · {}", refactored.len()),
                    pal.create_green,
                    pal,
                )),
        );
        for m in &refactored {
            list = list.child(explorer_file_card(
                "ref",
                m,
                selected_path.is_some_and(|sp| sp == m.path),
                pal,
                now,
            ));
        }
    }

    col()
        .grow(1.0)
        .w_full()
        .h_full()
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .child(list)
}

fn section_header(title: String, accent: Color, pal: &Palette) -> El {
    row()
        .w_full()
        .items_center()
        .gap(6.0)
        .px(4.0)
        .py(3.0)
        .child(status_dot(5.5, accent))
        .child(text(title).font(TYPE_MICRO).color(accent))
        .child(el().grow(1.0).h(1.0).fill(pal.tint(accent, 0.25)))
}
