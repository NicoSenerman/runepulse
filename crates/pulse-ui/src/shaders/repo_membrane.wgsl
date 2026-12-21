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

    let sz = max(u_rune.size, vec2<f32>(48.0, 48.0));
    let p = (in.uv - vec2<f32>(0.5, 0.5)) * sz;
    let d = length(p);
    let pad = 10.0;
    let radius = max(min(sz.x, sz.y) * 0.5 - pad, 16.0);
    if (d > radius + pad) {
        return vec4<f32>(0.0);
    }
    let aa = 1.1;

    let body_mask = 1.0 - smoothstep(radius - aa, radius + aa, d);
    let radial = clamp(d / radius, 0.0, 1.0);

    var rgb = mix(core_col, edge_col, radial * radial);

    // Subtle interior ambient signal wash near outer gravity ring
    let ring_wash = pow(radial, 3.0) * (0.05 + 0.13 * heat);
    rgb = mix(rgb, tint, ring_wash * body_mask);

    // Whisper-faint concentric inner guide track
    let guide_r = radius * 0.78;
    let guide = exp(-pow((d - guide_r) / 0.85, 2.0)) * body_mask;
    let guide_col = mix(edge_col * 0.84, tint, 0.35);
    rgb = mix(rgb, guide_col, guide * 0.24);

    // Crisp luminous orbital perimeter ring
    let breath = select(0.0, 0.5 + 0.5 * sin(u_rune.time * 1.9), active > 0.5);
    let rim_tint = mix(tint, warn_col, blocked);
    let rim_w = mix(1.3, 2.2, max(heat * 0.7, blocked));
    let rim = smoothstep(radius - rim_w - aa, radius - 0.3, d) * body_mask;
    let rim_strength = mix(0.38, 0.84, max(heat, blocked)) + 0.14 * breath;
    rgb = mix(rgb, rim_tint, clamp(rim * rim_strength, 0.0, 1.0));

    // Tight outer corona bloom
    let outside = max(d - radius, 0.0);
    let corona_drive = (0.14 + 0.34 * heat + 0.25 * blocked + 0.10 * breath);
    let corona = exp(-outside * 0.36) * corona_drive * smoothstep(pad, 0.0, outside);

    let body_a = body_mask * mix(0.86, 0.68, is_dark);
    let glow_a = clamp(corona, 0.0, 0.65) * (1.0 - body_mask);
    let out_a = clamp(body_a + glow_a, 0.0, 1.0);
    let out_rgb = select(
        rim_tint,
        (rgb * body_a + rim_tint * glow_a) / max(out_a, 0.0001),
        body_a > 0.001
    );

    return rune_from_srgb(vec4<f32>(clamp(out_rgb, vec3<f32>(0.0), vec3<f32>(1.0)), out_a));
}
