mod palettes;

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use pulse_protocol::{AgentStatus, PulseAction};
use rune::tok::Family;
use rune::{Color, TextStyle};
use rune_kit::{Kit, PaletteFocus, PaletteSeed};

use crate::orbit::metrics::{BLOAT_HIGH_LINES, BLOAT_WARN_LINES};
use crate::state::HostConnStatus;

use self::palettes::raw_palette;

/// Primary UI sans family (`Geist`, falling back to system UI sans).
pub const FONT_UI: Family = Family::Named("Geist");
/// Monospace family (`JetBrainsMono Nerd Font`, falling back to system monospace).
pub const FONT_MONO: Family = Family::Named("JetBrainsMono Nerd Font");

pub const TYPE_HERO: TextStyle = TextStyle::new(22.0, 650.0).family(FONT_UI).tracking(-0.4);
pub const TYPE_REPO: TextStyle = TextStyle::new(16.0, 650.0).family(FONT_UI).tracking(-0.25);
pub const TYPE_FILE: TextStyle = TextStyle::new(14.0, 600.0).family(FONT_UI).tracking(-0.15);
pub const TYPE_FILE_COOL: TextStyle = TextStyle::new(13.5, 500.0).family(FONT_UI).tracking(-0.1);
pub const TYPE_HUD: TextStyle = TextStyle::new(12.5, 500.0).family(FONT_UI);
pub const TYPE_HUD_BOLD: TextStyle = TextStyle::new(12.5, 650.0).family(FONT_UI);
pub const TYPE_MONO: TextStyle = TextStyle::new(11.5, 500.0)
    .family(FONT_MONO)
    .features("'tnum' 1");
pub const TYPE_MONO_NUM: TextStyle = TextStyle::new(12.0, 650.0)
    .family(FONT_MONO)
    .features("'tnum' 1");
pub const TYPE_MICRO: TextStyle = TextStyle::new(10.5, 650.0).family(FONT_MONO).tracking(0.65);

/// All 6 Monokai Pro color variants.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MonokaiVariant {
    Standard,
    Machine,
    Octagon,
    Ristretto,
    #[default]
    Spectrum,
    Remastered,
}

impl MonokaiVariant {
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Standard => "Pro",
            Self::Machine => "Machine",
            Self::Octagon => "Octagon",
            Self::Ristretto => "Ristretto",
            Self::Spectrum => "Spectrum",
            Self::Remastered => "Remastered",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Spectrum => Self::Standard,
            Self::Standard => Self::Machine,
            Self::Machine => Self::Octagon,
            Self::Octagon => Self::Ristretto,
            Self::Ristretto => Self::Remastered,
            Self::Remastered => Self::Spectrum,
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "standard" | "pro" | "default" => Some(Self::Standard),
            "machine" => Some(Self::Machine),
            "octagon" => Some(Self::Octagon),
            "ristretto" => Some(Self::Ristretto),
            "spectrum" => Some(Self::Spectrum),
            "remastered" => Some(Self::Remastered),
            _ => None,
        }
    }
}

/// Corner geometry presets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CornerStyle {
    Sharp,
    #[default]
    Squared,
    Rounded,
}

impl CornerStyle {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "sharp" => Some(Self::Sharp),
            "squared" => Some(Self::Squared),
            "rounded" => Some(Self::Rounded),
            _ => None,
        }
    }

    pub const fn radii(self) -> CornerRadii {
        match self {
            Self::Sharp => CornerRadii {
                panel: 0.0,
                card: 0.0,
                pill: 0.0,
                control: 0.0,
                keycap: 0.0,
                micro: 0.0,
            },
            Self::Squared => CornerRadii {
                panel: 6.0,
                card: 4.0,
                pill: 4.0,
                control: 3.0,
                keycap: 2.0,
                micro: 2.0,
            },
            Self::Rounded => CornerRadii {
                panel: 16.0,
                card: 12.0,
                pill: 8.0,
                control: 8.0,
                keycap: 6.0,
                micro: 4.0,
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CornerRadii {
    pub panel: f32,
    pub card: f32,
    pub pill: f32,
    pub control: f32,
    pub keycap: f32,
    pub micro: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ThemeConfig {
    pub variant: MonokaiVariant,
    pub dark: bool,
    pub corner_style: CornerStyle,
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self {
            variant: MonokaiVariant::Spectrum,
            dark: true,
            corner_style: CornerStyle::Squared,
        }
    }
}

impl ThemeConfig {
    /// Loads active Monokai Pro variant/mode/corner_style from `~/.config/runepulse/theme.toml`,
    /// falling back to optional desktop theme files if present.
    pub fn load_from_system() -> Self {
        let mut cfg = Self::default();
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/"));
        let state_home = std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/state"));

        for theme_toml in [
            home.join(".config/runepulse/theme.toml"),
            state_home.join("runeshell/theme.toml"),
        ] {
            if let Ok(raw) = std::fs::read_to_string(&theme_toml) {
                for line in raw.lines() {
                    let clean = line.split('#').next().unwrap_or("").trim();
                    let Some((k, v)) = clean.split_once('=') else {
                        continue;
                    };
                    let val = v.trim().trim_matches('"').trim_matches('\'');
                    match k.trim() {
                        "variant" => {
                            if let Some(var) = MonokaiVariant::parse(val) {
                                cfg.variant = var;
                            }
                        }
                        "mode" => {
                            if val.eq_ignore_ascii_case("light") {
                                cfg.dark = false;
                            } else if val.eq_ignore_ascii_case("dark") {
                                cfg.dark = true;
                            }
                        }
                        "corner_style" => {
                            if let Some(cs) = CornerStyle::parse(val) {
                                cfg.corner_style = cs;
                            }
                        }
                        _ => {}
                    }
                }
                return cfg;
            }
        }

        if let Ok(v) = std::fs::read_to_string(home.join(".config/monokai-variant"))
            && let Some(var) = MonokaiVariant::parse(&v)
        {
            cfg.variant = var;
        }
        if let Ok(m) = std::fs::read_to_string(state_home.join("theme_mode")) {
            cfg.dark = !m.trim().eq_ignore_ascii_case("light");
        }
        cfg
    }
}

pub const fn hex_to_rgb_f32(hex: u32) -> [f32; 3] {
    [
        ((hex >> 16) & 0xFF) as f32 / 255.0,
        ((hex >> 8) & 0xFF) as f32 / 255.0,
        (hex & 0xFF) as f32 / 255.0,
    ]
}

#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub variant: MonokaiVariant,
    pub dark: bool,
    pub radii: CornerRadii,
    pub bg: Color,
    pub stage_bg: Color,
    pub surface: Color,
    pub surface_alt: Color,
    pub surface_elevated: Color,
    pub border: Color,
    pub border_subtle: Color,
    pub panel_outline: Color,
    pub fg: Color,
    pub fg_dim: Color,
    pub muted: Color,
    pub scrim: Color,
    pub accent: Color,
    pub accent_cyan: Color,
    pub edit_amber: Color,
    pub create_green: Color,
    pub delete_coral: Color,
    pub blocked_yellow: Color,
    pub read_cyan: Color,
    pub search_violet: Color,
    pub bash_slate: Color,
    pub stage_bg_rgb: [f32; 3],
    pub bg_rgb: [f32; 3],
    pub surface_alt_rgb: [f32; 3],
    pub muted_rgb: [f32; 3],
    pub accent_rgb: [f32; 3],
    pub cyan_rgb: [f32; 3],
    pub amber_rgb: [f32; 3],
    pub green_rgb: [f32; 3],
    pub coral_rgb: [f32; 3],
    pub yellow_rgb: [f32; 3],
    pub purple_rgb: [f32; 3],
}

impl Palette {
    pub fn cached_kit(&self, theme: ThemeConfig) -> Rc<Kit> {
        thread_local! {
            static CACHE: RefCell<Option<(ThemeConfig, Rc<Kit>)>> = const { RefCell::new(None) };
        }
        CACHE.with(|cell| {
            if let Some((cached_theme, ref kit)) = *cell.borrow()
                && cached_theme == theme
            {
                return Rc::clone(kit);
            }
            let kit = Rc::new(self.to_kit());
            *cell.borrow_mut() = Some((theme, Rc::clone(&kit)));
            kit
        })
    }

    pub fn from_config(cfg: ThemeConfig) -> Self {
        let r = raw_palette(cfg.variant, cfg.dark);
        let fg = Color::srgb(r.fg);
        let border_strong = Color::srgb(r.border_strong);
        Self {
            variant: cfg.variant,
            dark: cfg.dark,
            radii: cfg.corner_style.radii(),
            bg: Color::srgb(r.bg),
            stage_bg: Color::srgb(r.bg_darker),
            surface: if cfg.dark {
                Color::srgb(r.bg)
            } else {
                Color::srgb(r.bg_elevated)
            },
            surface_alt: Color::srgb(r.bg_mid),
            surface_elevated: Color::srgb(r.bg_elevated),
            border: Color {
                a: if cfg.dark { 0.55 } else { 0.70 },
                ..border_strong
            },
            border_subtle: Color::srgb(r.border_subtle),
            panel_outline: if cfg.dark {
                Color { a: 0.09, ..fg }
            } else {
                Color {
                    a: 0.65,
                    ..border_strong
                }
            },
            fg,
            fg_dim: Color::srgb(r.fg_mid),
            muted: Color::srgb(r.fg_muted),
            scrim: if cfg.dark {
                Color::srgba(0x000000A8)
            } else {
                Color::srgba(0x29242A48)
            },
            accent: Color::srgb(r.accent),
            accent_cyan: Color::srgb(r.accent2),
            edit_amber: Color::srgb(r.orange),
            create_green: Color::srgb(r.green),
            delete_coral: Color::srgb(r.red),
            blocked_yellow: Color::srgb(r.yellow),
            read_cyan: Color::srgb(r.blue),
            search_violet: Color::srgb(r.purple),
            bash_slate: Color::srgb(r.fg_muted),
            stage_bg_rgb: hex_to_rgb_f32(r.bg_darker),
            bg_rgb: hex_to_rgb_f32(r.bg),
            surface_alt_rgb: hex_to_rgb_f32(r.bg_mid),
            muted_rgb: hex_to_rgb_f32(r.fg_muted),
            accent_rgb: hex_to_rgb_f32(r.accent),
            cyan_rgb: hex_to_rgb_f32(r.blue),
            amber_rgb: hex_to_rgb_f32(r.orange),
            green_rgb: hex_to_rgb_f32(r.green),
            coral_rgb: hex_to_rgb_f32(r.red),
            yellow_rgb: hex_to_rgb_f32(r.yellow),
            purple_rgb: hex_to_rgb_f32(r.purple),
        }
    }

    pub const fn action_color(&self, action: PulseAction) -> Color {
        match action {
            PulseAction::Edit => self.edit_amber,
            PulseAction::Create => self.create_green,
            PulseAction::Delete | PulseAction::BashError => self.delete_coral,
            PulseAction::Read => self.read_cyan,
            PulseAction::Search => self.search_violet,
            PulseAction::BashOk => self.bash_slate,
        }
    }

    pub const fn agent_status_color(&self, status: AgentStatus) -> Color {
        match status {
            AgentStatus::Working => self.edit_amber,
            AgentStatus::Blocked => self.blocked_yellow,
            AgentStatus::Done => self.create_green,
            AgentStatus::Idle | AgentStatus::Unknown => self.muted,
        }
    }

    pub const fn bloat_color(&self, lines: u32) -> Color {
        if lines >= BLOAT_HIGH_LINES {
            self.delete_coral
        } else if lines >= BLOAT_WARN_LINES {
            self.edit_amber
        } else {
            self.muted
        }
    }

    pub const fn host_status_color(
        &self,
        status: HostConnStatus,
        blocked: usize,
        edits: usize,
        active: usize,
    ) -> Color {
        if matches!(status, HostConnStatus::Offline) {
            self.muted
        } else if blocked > 0 {
            self.blocked_yellow
        } else if edits > 0 {
            self.edit_amber
        } else if active > 0 || matches!(status, HostConnStatus::Connected) {
            self.create_green
        } else {
            self.muted
        }
    }

    pub const fn tint(&self, c: Color, alpha: f32) -> Color {
        Color { a: alpha, ..c }
    }

    /// Builds a Monokai-Pro-synced `rune_kit::Kit` for DiffView, CodeView, Tree, and Markdown.
    pub fn to_kit(&self) -> Kit {
        let mut kit = Kit::from_palette_focus(
            PaletteSeed {
                bg: self.surface,
                fg: self.fg,
                accent: self.accent,
            },
            PaletteFocus::Accent,
        );
        kit.c.page = self.surface;
        kit.c.bg_base = self.surface;
        kit.c.layer_01 = self.surface_alt;
        kit.c.layer_02 = self.surface_elevated;
        kit.c.success.fg = self.create_green;
        kit.c.danger.fg = self.delete_coral;
        kit.c.warning.fg = self.blocked_yellow;
        kit.c.info.fg = self.accent_cyan;
        kit.radius.sm = self.radii.control;
        kit.radius.md = self.radii.card;
        kit.radius.lg = self.radii.panel;
        kit
    }
}

pub fn rgb_to_color(rgb: [f32; 3]) -> Color {
    Color::srgb_u8(
        (rgb[0].clamp(0.0, 1.0) * 255.0).round() as u8,
        (rgb[1].clamp(0.0, 1.0) * 255.0).round() as u8,
        (rgb[2].clamp(0.0, 1.0) * 255.0).round() as u8,
    )
}

pub fn lerp_rgb(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}
