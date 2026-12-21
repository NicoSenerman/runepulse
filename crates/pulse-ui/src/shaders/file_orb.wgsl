// Volumetric glass/plasma File Orb synced to active Monokai Pro palette (dark + light):
// - Size encodes line_count (architectural mass)
// - Concentric inner bloat strata rings at 400L+ (1 amber ring) and 800L+ (2 coral rings),
//   calmed down for untouched legacy monoliths and flared when crossing a threshold in-session
// - Growth-velocity arc: warm top-right swell on rapid session bloat, emerald-cyan inner sheen on refactor shrink
// - Seismic churn ticks driven by true thrash score (3m mutation velocity + line locality + bash error streak)
// - Interference double-rim when >=2 active agents collide on the same file
// - Expanding GPU sonar shockwave ring ONLY when freshly touched (< 20s)
@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let heat = rune_param(0u);
    let fresh = rune_param(1u);
    let is_dark = rune_param(2u);
    let is_hover = rune_param(3u);
    let tint = vec3<f32>(rune_param(4u), rune_param(5u), rune_param(6u));
    let bloat_tier = rune_param(7u);
    let churn_norm = rune_param(8u);
    let selected = rune_param(9u);
    let core_base = vec3<f32>(rune_param(10u), rune_param(11u), rune_param(12u));
    let coral = vec3<f32>(rune_param(13u), rune_param(14u), rune_param(15u));
    let amber = vec3<f32>(rune_param(16u), rune_param(17u), rune_param(18u));
    let yellow = vec3<f32>(rune_param(19u), rune_param(20u), rune_param(21u));
    let green = vec3<f32>(rune_param(22u), rune_param(23u), rune_param(24u));
    let growth_norm = rune_param(25u);       // [-1.0, 1.0]: negative = shrink, positive = session bloat
    let crossed = rune_param(26u);           // 1.0 if file crossed 400L or 800L this session
    let legacy_quiet = rune_param(27u);      // 1.0 if >=800L legacy file with tiny session delta
    let contested = rune_param(28u);         // 1.0 if >=2 active agents mutating this file

    let sz = max(u_rune.size, vec2<f32>(24.0, 24.0));
    let p = (in.uv - vec2<f32>(0.5, 0.5)) * sz;
    let d = length(p);
    let halo_pad = 16.0;
    let radius = max(min(sz.x, sz.y) * 0.5 - halo_pad, 8.0);
    if (d > radius + halo_pad) {
        return vec4<f32>(0.0);
    }
    let aa = 1.0;
    var ang = 0.0;
    if (churn_norm > 0.01 || growth_norm > 0.20 || contested > 0.5) {
        ang = atan2(p.y, p.x);
    }

    let body_mask = 1.0 - smoothstep(radius - aa, radius + aa, d);
    let radial = clamp(d / radius, 0.0, 1.0);

    // Volumetric spherical glass core built on active Monokai surface (dark + crisp light mode)
    let shell_col = mix(core_base * 0.91, core_base + vec3<f32>(0.06, 0.06, 0.07), is_dark);
    var rgb = mix(core_base, shell_col, radial * radial);

    // Inner luminous core + radial energy saturation driven by action tint & heat
    let core_glow = exp(-radial * radial * 2.6);
    let shell_tint = pow(radial, 1.85);
    let fill_strength = (0.16 + 0.30 * heat + 0.14 * fresh + 0.12 * is_hover) * mix(0.86, 1.0, is_dark);
    rgb = mix(rgb, tint, clamp(fill_strength * (0.45 * core_glow + 0.72 * shell_tint), 0.0, 0.76));

    // Monolith danger core warmth for 800L+ files (calmer for legacy giants with tiny edits)
    if (bloat_tier > 1.5) {
        let core_w = mix(0.24, 0.11, legacy_quiet);
        rgb = mix(rgb, coral, core_glow * core_w * body_mask);
    }

    // Refactor shrinkage sheen (emerald-cyan calm inner glow when net lines decreased)
    if (growth_norm < -0.20) {
        let shrink_ring = exp(-pow((d - radius * 0.64) / 2.2, 2.0)) * body_mask;
        rgb = mix(rgb, green, shrink_ring * (-growth_norm) * 0.55);
    }

    // Subtle top-left glass specular crescent (controlled on light mode so it never blows out white)
    let spec_p = (p / radius) - vec2<f32>(-0.28, -0.34);
    let spec = exp(-dot(spec_p, spec_p) * 5.2) * mix(0.08, 0.15, is_dark) * body_mask;
    rgb = rgb + vec3<f32>(spec);

    // Architectural bloat strata rings (400L+ = 1 amber ring, 800L+ = 2 coral rings)
    if (bloat_tier > 0.5) {
        let strata_col = select(amber, coral, bloat_tier > 1.5);
        let flare = select(1.0, 0.85 + 0.25 * sin(u_rune.time * 4.2), crossed > 0.5);
        let base_alpha = mix(0.78, 0.42, legacy_quiet) * flare;
        let r1 = exp(-pow((d - radius * 0.74) / 1.15, 2.0)) * body_mask;
        rgb = mix(rgb, strata_col, clamp(r1 * base_alpha, 0.0, 0.95));
        if (bloat_tier > 1.5) {
            let r2 = exp(-pow((d - radius * 0.52) / 1.05, 2.0)) * body_mask;
            rgb = mix(rgb, strata_col, clamp(r2 * base_alpha * 0.80, 0.0, 0.85));
        }
    }

    // Thrash / death-loop seismic bezel ticks around inner perimeter
    if (churn_norm > 0.01) {
        let ticks = smoothstep(0.68, 0.96, abs(cos(ang * 10.0)));
        let ring_band = exp(-pow((d - (radius - 3.6)) / 1.45, 2.0)) * body_mask;
        let pulse = select(1.0, 0.72 + 0.28 * sin(u_rune.time * 6.5), churn_norm >= 0.45);
        let tick_col = mix(yellow, coral, clamp((churn_norm - 0.45) * 1.8, 0.0, 1.0));
        rgb = mix(rgb, tick_col, ticks * ring_band * churn_norm * pulse * 0.88);
    }

    // Razor-sharp glass rim (dark mode brightens toward warm white; light mode deepens into saturated tint)
    let rim_w = mix(1.4, 2.4, max(heat, is_hover)) + 0.8 * selected;
    let rim = smoothstep(radius - rim_w - aa, radius - 0.25, d) * body_mask;
    let hot_rim_target = mix(tint * 0.70, vec3<f32>(1.0, 0.99, 0.96), is_dark);
    let base_rim = mix(tint, hot_rim_target, fresh * 0.42 + is_hover * 0.20);
    let rim_col = mix(base_rim, yellow, selected * 0.65);
    let rim_strength = mix(0.55, 0.98, max(max(heat, fresh), max(is_hover, selected)));
    rgb = mix(rgb, rim_col, clamp(rim * rim_strength, 0.0, 1.0));

    // Outer telemetry bands: halo + growth swell arc + contention interference rim + sonar ripple
    let outside = max(d - radius, 0.0);
    let halo_drive = (0.08 + 0.34 * heat + 0.32 * fresh + 0.26 * is_hover + 0.24 * selected) * mix(0.75, 1.0, is_dark);
    let halo = exp(-outside * mix(0.42, 0.24, max(fresh, is_hover))) * halo_drive * smoothstep(halo_pad, 0.0, outside);

    // Session growth swell arc on top-right outer rim (-105deg .. +15deg)
    var swell_a = 0.0;
    var swell_col = amber;
    if (growth_norm > 0.20) {
        let arc_mask = smoothstep(-2.1, -1.7, ang) * (1.0 - smoothstep(0.15, 0.55, ang));
        let arc_band = exp(-pow((outside - 3.2) / 1.25, 2.0));
        swell_a = arc_mask * arc_band * clamp(growth_norm, 0.0, 1.0) * 0.85 * step(0.0, d - radius);
        swell_col = select(amber, coral, crossed > 0.5 || bloat_tier > 1.5);
    }

    // Multi-agent contention interference double-rim (alternating coral/yellow dashes)
    var contest_a = 0.0;
    var contest_col = coral;
    if (contested > 0.5) {
        let dash = smoothstep(-0.15, 0.15, sin(ang * 12.0 + u_rune.time * 2.4));
        let outer_band = exp(-pow((outside - 4.2) / 1.2, 2.0));
        contest_a = outer_band * 0.88 * step(0.0, d - radius);
        contest_col = mix(yellow, coral, dash);
    }

    var ripple = 0.0;
    if (fresh > 0.01) {
        let phase = fract(u_rune.time * 0.55);
        let wave_pos = phase * (halo_pad - 1.5);
        let ring = exp(-pow((outside - wave_pos) / 1.35, 2.0));
        ripple = ring * (1.0 - phase) * fresh * 0.90 * step(0.0, d - radius + 0.5);
    }

    let body_a = body_mask * mix(0.97, 0.93, is_dark);
    let glow_a = clamp(halo + ripple + swell_a + contest_a, 0.0, 0.95) * (1.0 - body_mask);
    let out_a = clamp(body_a + glow_a, 0.0, 1.0);
    var glow_rgb = mix(rim_col, hot_rim_target, ripple * 0.42);
    if (swell_a > 0.05) {
        glow_rgb = mix(glow_rgb, swell_col, clamp(swell_a * 1.1, 0.0, 0.95));
    }
    if (contest_a > 0.05) {
        glow_rgb = mix(glow_rgb, contest_col, clamp(contest_a * 1.1, 0.0, 0.95));
    }
    let out_rgb = select(
        glow_rgb,
        (rgb * body_a + glow_rgb * glow_a) / max(out_a, 0.0001),
        body_a > 0.001
    );

    return rune_from_srgb(vec4<f32>(clamp(out_rgb, vec3<f32>(0.0), vec3<f32>(1.0)), out_a));
}
