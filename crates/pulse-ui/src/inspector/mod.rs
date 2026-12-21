mod agent;
mod body;
mod file;
mod folder;

use rune::{El, col};
use rune_kit::Kit;

use crate::state::{AppState, DockMode, InspectorState, ViewportProfile};
use crate::theme::Palette;
use crate::widgets::modal_scrim;

pub fn build_inspector_overlay(
    s: &AppState,
    pal: &Palette,
    kit: &Kit,
    effective_vp: [f32; 2],
) -> Option<El> {
    let vp = ViewportProfile::from_size(effective_vp);
    let inspector = s.inspector.as_ref()?;
    match inspector {
        InspectorState::File(fi) => {
            if s.docked_split && vp.can_dock_split() {
                None
            } else {
                Some(modal_scrim(
                    "inspector-scrim",
                    file::build_file_inspector_card(s, fi, pal, kit, false, effective_vp),
                    pal,
                    |st, tx| st.close_inspector(tx),
                ))
            }
        }
        InspectorState::Folder(fo) => Some(modal_scrim(
            "inspector-scrim",
            folder::build_folder_inspector_card(s, fo, pal, kit, effective_vp),
            pal,
            |st, tx| st.close_inspector(tx),
        )),
        InspectorState::Agent(ap) => Some(modal_scrim(
            "inspector-scrim",
            agent::build_agent_popover_card(s, ap, pal, effective_vp),
            pal,
            |st, tx| st.close_inspector(tx),
        )),
    }
}

pub fn build_docked_inspector(
    s: &AppState,
    pal: &Palette,
    kit: &Kit,
    effective_vp: [f32; 2],
) -> Option<El> {
    let vp = ViewportProfile::from_size(effective_vp);
    if !(s.docked_split && vp.can_dock_split()) {
        return None;
    }
    let Some(InspectorState::File(ref fi)) = s.inspector else {
        return None;
    };
    if vp.dock_mode == DockMode::Overlay {
        return None;
    }
    Some(
        col()
            .key("docked-inspector-pane")
            .w_full()
            .h_full()
            .min_w(0.0)
            .min_h(0.0)
            .clip_soft(0.0)
            .child(file::build_file_inspector_card(
                s,
                fi,
                pal,
                kit,
                true,
                effective_vp,
            )),
    )
}
