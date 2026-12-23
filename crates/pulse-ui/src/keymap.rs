use rune::{Key, KeyEvent, Tx};

use crate::state::selectors::is_modal_open;
use crate::state::{AppState, ExplorerLens, InspectorState, StageFilter};

pub fn handle_global_key(s: &mut AppState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if (ev.mods.ctrl || ev.mods.cmd) && !ev.mods.alt {
        if let Key::Text(ref t) = ev.key
            && matches!(t.as_str(), "q" | "Q" | "w" | "W")
        {
            tx.quit();
            return true;
        }
        return false;
    }
    if ev.mods.alt {
        return false;
    }

    let modal_open = is_modal_open(s);
    let in_folder = matches!(s.inspector, Some(InspectorState::Folder(_)));
    let search_focused = in_folder
        && (tx.focus_within("folder-search-wrap")
            || matches!(
                &s.inspector,
                Some(InspectorState::Folder(fo)) if fo.search_edit.focused
            ));
    let tree_focused = in_folder && tx.focus_within("folder-tree");

    if search_focused && ev.key != Key::Escape {
        return false;
    }

    match &ev.key {
        Key::Escape => {
            if search_focused {
                if let Some(InspectorState::Folder(ref mut fo)) = s.inspector
                    && !fo.search_edit.text.is_empty()
                {
                    fo.clear_search();
                    return true;
                }
                tx.focus("folder-tree", false);
                return true;
            }
            if s.help_open {
                s.help_open = false;
                return true;
            }
            if s.inspector.is_some() {
                s.close_inspector(tx);
                return true;
            }
            if s.focused_repo.is_some() {
                s.clear_focused_repo(tx);
                return true;
            }
            if s.spotlight_away {
                s.spotlight_away = false;
                return true;
            }
            if s.filter != StageFilter::All {
                s.filter = StageFilter::All;
                return true;
            }
            false
        }
        Key::Left if matches!(s.inspector, Some(InspectorState::File(_))) => {
            s.step_inspector_file(-1, tx);
            true
        }
        Key::Right if matches!(s.inspector, Some(InspectorState::File(_))) => {
            s.step_inspector_file(1, tx);
            true
        }
        Key::Tab if !modal_open => {
            s.toggle_view_mode();
            true
        }
        Key::Text(t) => match t.as_str() {
            // Preserve Rune Tree's native type-ahead search while the tree has focus.
            _ if tree_focused && t.len() == 1 && !matches!(t.as_str(), "/" | "[" | "]" | "?") => {
                false
            }
            "?" => {
                s.help_open = !s.help_open;
                true
            }
            "q" | "Q" if !modal_open && s.inspector.is_none() => {
                tx.quit();
                true
            }
            "1" | "2" | "3" if in_folder => {
                if let Some(InspectorState::Folder(ref mut fo)) = s.inspector {
                    fo.lens = ExplorerLens::from_index((t.as_bytes()[0] - b'1') as usize);
                }
                true
            }
            "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" if !modal_open => {
                let idx = (t.as_bytes()[0] - b'1') as usize;
                if idx < s.hosts.len() {
                    s.select_host_index(idx);
                } else if idx == s.hosts.len() {
                    s.select_all_hosts();
                }
                true
            }
            "*" if !modal_open => {
                s.select_all_hosts();
                true
            }
            "+" | "=" if !modal_open => {
                s.zoom_active_by(1.25, tx);
                true
            }
            "-" | "_" if !modal_open => {
                s.zoom_active_by(0.8, tx);
                true
            }
            "0" if !modal_open => {
                s.reset_active_zoom(tx);
                true
            }
            "a" | "A" if !modal_open => {
                s.filter = StageFilter::All;
                true
            }
            "!" | "b" | "B" if !modal_open => {
                s.jump_to_next_blocked_or_error();
                true
            }
            "e" | "E" if !modal_open => {
                s.toggle_filter(StageFilter::EditsOnly);
                true
            }
            "l" | "L" if !modal_open => {
                s.toggle_filter(StageFilter::LargeFiles);
                true
            }
            "t" | "T" if !modal_open => {
                s.toggle_theme_mode();
                true
            }
            "v" | "V" if !modal_open => {
                s.cycle_theme_variant();
                true
            }
            "f" | "F" | "s" | "S" => {
                if s.can_dock_split() && matches!(s.inspector, Some(InspectorState::File(_))) {
                    s.toggle_docked_split(tx);
                    return true;
                }
                false
            }
            " " if !modal_open => {
                s.toggle_freeze();
                true
            }
            "[" if matches!(
                s.inspector,
                Some(InspectorState::File(_) | InspectorState::Folder(_))
            ) =>
            {
                s.step_inspector_file(-1, tx);
                true
            }
            "]" if matches!(
                s.inspector,
                Some(InspectorState::File(_) | InspectorState::Folder(_))
            ) =>
            {
                s.step_inspector_file(1, tx);
                true
            }
            "/" if matches!(s.inspector, Some(InspectorState::Folder(_))) => {
                tx.focus_in("folder-search-wrap", "input", true);
                true
            }
            "d" | "D"
                if matches!(
                    s.inspector,
                    Some(InspectorState::File(_) | InspectorState::Folder(_))
                ) =>
            {
                s.cycle_inspector_diff_base();
                true
            }
            "r" | "R" => s.refresh_active_file(),
            "z" | "Z" => s.open_active_file_in_zed(),
            "h" | "H" => s.focus_active_agent_in_herdr(),
            "c" | "C" => s.copy_active_nudge(tx),
            "w" | "W" if !modal_open => {
                s.toggle_away_spotlight();
                true
            }
            "m" | "M" if !modal_open => {
                s.mark_caught_up();
                true
            }
            "." if s.story_step.is_some() => s.advance_story_beat(),
            _ => false,
        },
        _ => false,
    }
}
