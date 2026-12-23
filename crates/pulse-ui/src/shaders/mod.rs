use std::sync::OnceLock;

use rune::{ElementShader, ShaderSpec};

use crate::theme::Palette;

const REPO_MEMBRANE_WGSL: &str = include_str!("repo_membrane.wgsl");
const FILE_ORB_WGSL: &str = include_str!("file_orb.wgsl");
const AGENT_TETHER_WGSL: &str = include_str!("agent_tether.wgsl");
const RADAR_ORB_WGSL: &str = include_str!("radar_orb.wgsl");

fn repo_membrane_spec() -> &'static ShaderSpec {
    static SPEC: OnceLock<ShaderSpec> = OnceLock::new();
    SPEC.get_or_init(|| ShaderSpec::new(REPO_MEMBRANE_WGSL))
}

fn file_orb_spec() -> &'static ShaderSpec {
    static SPEC: OnceLock<ShaderSpec> = OnceLock::new();
    SPEC.get_or_init(|| ShaderSpec::new(FILE_ORB_WGSL))
}

fn agent_tether_spec() -> &'static ShaderSpec {
    static SPEC: OnceLock<ShaderSpec> = OnceLock::new();
    SPEC.get_or_init(|| ShaderSpec::new(AGENT_TETHER_WGSL))
}

fn radar_orb_spec() -> &'static ShaderSpec {
    static SPEC: OnceLock<ShaderSpec> = OnceLock::new();
    SPEC.get_or_init(|| ShaderSpec::new(RADAR_ORB_WGSL))
}

pub fn all_prewarm_shaders() -> Vec<ShaderSpec> {
    vec![
        repo_membrane_spec().clone(),
        file_orb_spec().clone(),
        agent_tether_spec().clone(),
        radar_orb_spec().clone(),
    ]
}

pub struct RepoMembraneUniforms {
    pub heat: f32,
    pub active: bool,
    pub blocked: bool,
    pub grabbed: bool,
    pub stretch: [f32; 2],
    pub tint_rgb: [f32; 3],
    pub animate: bool,
}

impl RepoMembraneUniforms {
    pub fn build(self, pal: &Palette) -> ElementShader {
        ElementShader::new(repo_membrane_spec())
            .uniform_f32(self.heat)
            .uniform_f32(if self.active { 1.0 } else { 0.0 })
            .uniform_f32(if self.blocked { 1.0 } else { 0.0 })
            .uniform_f32(if pal.dark { 1.0 } else { 0.0 })
            .uniform_f32(self.tint_rgb[0])
            .uniform_f32(self.tint_rgb[1])
            .uniform_f32(self.tint_rgb[2])
            .uniform_f32(pal.bg_rgb[0])
            .uniform_f32(pal.bg_rgb[1])
            .uniform_f32(pal.bg_rgb[2])
            .uniform_f32(pal.surface_alt_rgb[0])
            .uniform_f32(pal.surface_alt_rgb[1])
            .uniform_f32(pal.surface_alt_rgb[2])
            .uniform_f32(pal.yellow_rgb[0])
            .uniform_f32(pal.yellow_rgb[1])
            .uniform_f32(pal.yellow_rgb[2])
            .uniform_f32(if self.grabbed { 1.0 } else { 0.0 })
            .uniform_f32(self.stretch[0])
            .uniform_f32(self.stretch[1])
            .clock(self.animate)
    }
}

pub struct FileOrbUniforms {
    pub heat: f32,
    pub freshness: f32,
    pub hovered: bool,
    pub tint_rgb: [f32; 3],
    pub bloat_tier: f32,
    pub churn_norm: f32,
    pub selected: bool,
    pub growth_norm: f32,
    pub threshold_crossed: bool,
    pub legacy_quiet: bool,
    pub contested: bool,
    pub animate: bool,
}

impl FileOrbUniforms {
    pub fn build(self, pal: &Palette) -> ElementShader {
        ElementShader::new(file_orb_spec())
            .uniform_f32(self.heat)
            .uniform_f32(self.freshness)
            .uniform_f32(if pal.dark { 1.0 } else { 0.0 })
            .uniform_f32(if self.hovered { 1.0 } else { 0.0 })
            .uniform_f32(self.tint_rgb[0])
            .uniform_f32(self.tint_rgb[1])
            .uniform_f32(self.tint_rgb[2])
            .uniform_f32(self.bloat_tier)
            .uniform_f32(self.churn_norm)
            .uniform_f32(if self.selected { 1.0 } else { 0.0 })
            .uniform_f32(pal.bg_rgb[0])
            .uniform_f32(pal.bg_rgb[1])
            .uniform_f32(pal.bg_rgb[2])
            .uniform_f32(pal.coral_rgb[0])
            .uniform_f32(pal.coral_rgb[1])
            .uniform_f32(pal.coral_rgb[2])
            .uniform_f32(pal.amber_rgb[0])
            .uniform_f32(pal.amber_rgb[1])
            .uniform_f32(pal.amber_rgb[2])
            .uniform_f32(pal.yellow_rgb[0])
            .uniform_f32(pal.yellow_rgb[1])
            .uniform_f32(pal.yellow_rgb[2])
            .uniform_f32(pal.green_rgb[0])
            .uniform_f32(pal.green_rgb[1])
            .uniform_f32(pal.green_rgb[2])
            .uniform_f32(self.growth_norm.clamp(-1.0, 1.0))
            .uniform_f32(if self.threshold_crossed { 1.0 } else { 0.0 })
            .uniform_f32(if self.legacy_quiet { 1.0 } else { 0.0 })
            .uniform_f32(if self.contested { 1.0 } else { 0.0 })
            .clock(self.animate)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CurveMode {
    Tether,
    ThrashTether,
    CloneChord,
}

pub struct AgentTetherUniforms {
    pub p0: [f32; 2],
    pub p1: [f32; 2],
    pub p2: [f32; 2],
    pub tint_rgb: [f32; 3],
    pub intensity: f32,
    pub animated: bool,
    pub mode: CurveMode,
    pub tension: f32,
    /// Shared Rune shader clock timestamp when released (`< 0.0` while actively held / resting).
    pub release_t: f32,
}

impl AgentTetherUniforms {
    pub fn build(self) -> ElementShader {
        let mode_f = match self.mode {
            CurveMode::Tether => 0.0,
            CurveMode::ThrashTether => 1.0,
            CurveMode::CloneChord => 2.0,
        };
        let needs_clock = self.animated
            && (self.mode != CurveMode::CloneChord || self.tension > 0.02 || self.release_t >= 0.0);
        ElementShader::new(agent_tether_spec())
            .uniform_f32(self.p0[0])
            .uniform_f32(self.p0[1])
            .uniform_f32(self.p1[0])
            .uniform_f32(self.p1[1])
            .uniform_f32(self.p2[0])
            .uniform_f32(self.p2[1])
            .uniform_f32(self.tint_rgb[0])
            .uniform_f32(self.tint_rgb[1])
            .uniform_f32(self.tint_rgb[2])
            .uniform_f32(self.intensity)
            .uniform_f32(if needs_clock { 1.0 } else { 0.0 })
            .uniform_f32(mode_f)
            .uniform_f32(self.tension.clamp(0.0, 1.0))
            .uniform_f32(self.release_t)
            .clock(needs_clock)
    }
}

pub fn radar_orb_shader(pal: &Palette, connected: bool, animate: bool) -> ElementShader {
    ElementShader::new(radar_orb_spec())
        .uniform_f32(if connected { 1.0 } else { 0.0 })
        .uniform_f32(pal.bg_rgb[0])
        .uniform_f32(pal.bg_rgb[1])
        .uniform_f32(pal.bg_rgb[2])
        .uniform_f32(pal.cyan_rgb[0])
        .uniform_f32(pal.cyan_rgb[1])
        .uniform_f32(pal.cyan_rgb[2])
        .clock(animate)
}
