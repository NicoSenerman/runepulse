/// Screen geometry classification for responsive multi-monitor adaptation
/// (vertical portrait monitors, mid laptop displays, and wide desktop monitors).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScreenClass {
    /// Tall portrait monitor (e.g. 900x1600, 1080x1920) or narrow tiled pane (< 980px wide).
    Portrait,
    /// Mid-sized landscape display (e.g. 1360x860, 1440x900 laptop).
    Compact,
    /// Wide desktop display (>= 1640px wide, landscape).
    Wide,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockMode {
    /// Side-by-side split (stage left, inspector right) on landscape displays.
    Right,
    /// Stacked vertical split (live orbit top, file inspector bottom) on tall portrait monitors.
    Bottom,
    /// Centered modal overlay on very small panes.
    Overlay,
}

#[derive(Clone, Copy, Debug)]
pub struct ViewportProfile {
    pub width: f32,
    pub height: f32,
    pub class: ScreenClass,
    pub dock_mode: DockMode,
    /// Two-row compact HUD when horizontal space is tight (< 880px).
    pub two_row_hud: bool,
    /// Hide brand text when width < 1120px to keep all controls visible on one row.
    pub compact_hud: bool,
    /// Show full legend in bottom bar.
    pub show_bottom_legend: bool,
    /// Show shortened legend on mid screens.
    pub compact_legend: bool,
}

impl ViewportProfile {
    pub fn from_size(viewport: [f32; 2]) -> Self {
        let width = viewport[0].max(360.0);
        let height = viewport[1].max(360.0);
        let is_tall = height > width * 1.08;
        let class = if is_tall || width < 980.0 {
            ScreenClass::Portrait
        } else if width >= 1640.0 && width >= height * 1.15 {
            ScreenClass::Wide
        } else {
            ScreenClass::Compact
        };

        let dock_mode = if !is_tall && width >= 1180.0 {
            DockMode::Right
        } else if is_tall && height >= 1040.0 && width >= 620.0 {
            DockMode::Bottom
        } else {
            DockMode::Overlay
        };

        let two_row_hud = width < 880.0;
        let compact_hud = width < 1140.0;
        let show_bottom_legend = width >= 1060.0 && !is_tall;
        let compact_legend = (1060.0..1420.0).contains(&width);

        Self {
            width,
            height,
            class,
            dock_mode,
            two_row_hud,
            compact_hud,
            show_bottom_legend,
            compact_legend,
        }
    }

    pub fn is_portrait(self) -> bool {
        self.class == ScreenClass::Portrait
    }

    pub fn is_wide(self) -> bool {
        self.class == ScreenClass::Wide
    }

    pub fn can_dock_split(self) -> bool {
        self.dock_mode != DockMode::Overlay
    }

    pub fn hud_height(self) -> f32 {
        if self.two_row_hud { 82.0 } else { 46.0 }
    }

    pub fn bottom_bar_height(self) -> f32 {
        32.0
    }

    pub fn chrome_height(self) -> f32 {
        self.hud_height() + self.bottom_bar_height() + 2.0
    }

    /// Docked right-pane width when `dock_mode == DockMode::Right`.
    pub fn docked_right_width_for_ratio(self, stage_ratio: f32) -> f32 {
        let r = stage_ratio.clamp(0.32, 0.72);
        (self.width * (1.0 - r)).clamp(380.0, self.width - 360.0)
    }

    pub fn docked_right_width(self) -> f32 {
        match self.class {
            ScreenClass::Wide => (self.width * 0.44).clamp(580.0, 940.0),
            _ => (self.width * 0.50).clamp(480.0, 760.0),
        }
    }

    /// Docked bottom-pane height when `dock_mode == DockMode::Bottom`.
    pub fn docked_bottom_height_for_ratio(self, stage_ratio: f32) -> f32 {
        let avail = (self.height - self.chrome_height()).max(420.0);
        let r = stage_ratio.clamp(0.28, 0.70);
        (avail * (1.0 - r)).clamp(260.0, avail - 240.0)
    }

    pub fn docked_bottom_height(self) -> f32 {
        let avail = (self.height - self.chrome_height()).max(420.0);
        (avail * 0.54).clamp(360.0, avail * 0.60)
    }

    /// Expected stage `(w, h)` accounting for chrome and an active draggable docked split.
    pub fn expected_stage_size_with_ratios(
        self,
        is_docked: bool,
        ratio_h: f32,
        ratio_v: f32,
    ) -> (f32, f32) {
        let avail_h = (self.height - self.chrome_height()).max(320.0);
        if !is_docked {
            return (self.width, avail_h);
        }
        match self.dock_mode {
            DockMode::Right => (
                (self.width - self.docked_right_width_for_ratio(ratio_h)).max(360.0),
                avail_h,
            ),
            DockMode::Bottom => (
                self.width,
                (avail_h - self.docked_bottom_height_for_ratio(ratio_v)).max(240.0),
            ),
            DockMode::Overlay => (self.width, avail_h),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_vertical_laptop_and_wide_monitors() {
        let vertical = ViewportProfile::from_size([1080.0, 1920.0]);
        assert_eq!(vertical.class, ScreenClass::Portrait);
        assert_eq!(vertical.dock_mode, DockMode::Bottom);
        assert!(!vertical.two_row_hud);

        let narrow_vertical = ViewportProfile::from_size([760.0, 1440.0]);
        assert_eq!(narrow_vertical.class, ScreenClass::Portrait);
        assert_eq!(narrow_vertical.dock_mode, DockMode::Bottom);
        assert!(narrow_vertical.two_row_hud);

        let laptop = ViewportProfile::from_size([1360.0, 860.0]);
        assert_eq!(laptop.class, ScreenClass::Compact);
        assert_eq!(laptop.dock_mode, DockMode::Right);
        assert!(!laptop.two_row_hud);

        let wide = ViewportProfile::from_size([2200.0, 1200.0]);
        assert_eq!(wide.class, ScreenClass::Wide);
        assert_eq!(wide.dock_mode, DockMode::Right);
        assert!(wide.docked_right_width() <= 940.0);
        assert!(wide.show_bottom_legend && !wide.compact_legend);
    }
}
