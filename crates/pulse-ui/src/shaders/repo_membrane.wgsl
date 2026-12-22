// Translucent circular Repo Gravity Well synced to the active Monokai Pro variant.
@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let heat = rune_param(0u);
    let active = rune_param(1u);
    let blocked = rune_param(2u);
    let is_dark = rune_param(3u);
    let tint = vec3<f32>(rune_param(4u), rune_param(5u), rune_param(6u));
    let core_col = vec3<f32>(rune_param(7u), rune_param(8u), rune_param(9u));
    let edge_col = vec3<f32>(rune_param(10u), rune_param(11u), rune_param(12u));
    let warn_col = vec3<f32>(rune_param(13u), rune_param(14u), rune_param(15u));
    let grabbed = rune_param(16u);
    let stretch_v = vec2<f32>(rune_param(17u), rune_param(18u));

    let sz = max(u_rune.size, vec2<f32>(48.0, 48.0));
    let p = (in.uv - vec2<f32>(0.5, 0.5)) * sz;
    let pad = 22.0;
    let radius = max(min(sz.x, sz.y) * 0.5 - pad, 16.0);

    // 360° area-preserving liquid ellipse stretch aligned with drag velocity.
    let speed = min(length(stretch_v), 1.0);
    var p_def = p;
    if (speed > 0.002) {
        let dir = stretch_v / speed;
        let max_frac = min(0.062, 10.5 / radius);
        let stretch = 1.0 + max_frac * speed;
        let squash = 1.0 / stretch;
        let p_par = dot(p, dir);
        let p_perp = p - dir * p_par;
        p_def = dir * (p_par / stretch) + p_perp / squash;
    }
    let d = length(p_def);
    let corona_reach = 10.0;
    if (d > radius + corona_reach + 1.0) {
        return vec4<f32>(0.0);
    }
    let aa = 1.1;

    let body_mask = 1.0 - smoothstep(radius - aa, radius + aa, d);
    let radial = clamp(d / radius, 0.0, 1.0);

    var rgb = mix(core_col, edge_col, radial * radial);

    // Subtle interior ambient signal wash near outer gravity ring (+ gentle pickup lift when grabbed)
    let ring_wash = pow(radial, 3.0) * (0.05 + 0.13 * heat);
    rgb = mix(rgb, tint, clamp((ring_wash + 0.055 * grabbed) * body_mask, 0.0, 1.0));

    // Whisper-faint concentric inner guide track
    let guide_r = radius * 0.78;
    let guide = exp(-pow((d - guide_r) / 0.85, 2.0)) * body_mask;
    let guide_col = mix(edge_col * 0.84, tint, 0.35);
    rgb = mix(rgb, guide_col, guide * (0.24 + 0.12 * grabbed));

    // Crisp luminous orbital perimeter ring (steady lift + warm-white specular push when grabbed)
    let breath = select(0.0, 0.5 + 0.5 * sin(u_rune.time * 1.9), active > 0.5);
    let base_rim = mix(tint, warn_col, blocked);
    let grab_highlight = select(base_rim * 0.82, vec3<f32>(1.0, 0.99, 0.96), is_dark > 0.5);
    let rim_tint = mix(base_rim, grab_highlight, 0.26 * grabbed);
    let rim_w = mix(1.3, 2.2, max(heat * 0.7, blocked)) + 0.85 * grabbed;
    let rim = smoothstep(radius - rim_w - aa, radius - 0.3, d) * body_mask;
    let rim_strength = mix(0.38, 0.84, max(heat, blocked)) + 0.14 * breath + 0.24 * grabbed;
    rgb = mix(rgb, rim_tint, clamp(rim * rim_strength, 0.0, 1.0));

    // Tight outer corona bloom (attenuated in Light Mode so halos stay crisp)
    let outside = max(d - radius, 0.0);
    let mode_glow = mix(0.45, 1.0, is_dark);
    let corona_drive = (0.14 + 0.34 * heat + 0.25 * blocked + 0.10 * breath + 0.22 * grabbed) * mode_glow;
    let corona = exp(-outside * 0.36) * corona_drive * smoothstep(corona_reach, 0.0, outside);

    let body_a = body_mask * mix(0.86, 0.68, is_dark);
    let glow_a = clamp(corona, 0.0, 0.68) * (1.0 - body_mask);
    let out_a = clamp(body_a + glow_a, 0.0, 1.0);
    let out_rgb = select(
        rim_tint,
        (rgb * body_a + rim_tint * glow_a) / max(out_a, 0.0001),
        body_a > 0.001
    );

    return rune_from_srgb(vec4<f32>(clamp(out_rgb, vec3<f32>(0.0), vec3<f32>(1.0)), out_a));
}
