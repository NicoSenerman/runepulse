// Monokai Pro atmospheric telemetry backdrop with subtle variant-matched washes & 32px dot matrix.
@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let is_dark = rune_param(0u);
    let base_col = vec3<f32>(rune_param(1u), rune_param(2u), rune_param(3u));
    let glow1_col = vec3<f32>(rune_param(4u), rune_param(5u), rune_param(6u));
    let glow2_col = vec3<f32>(rune_param(7u), rune_param(8u), rune_param(9u));
    let dot_col = vec3<f32>(rune_param(10u), rune_param(11u), rune_param(12u));

    let sz = max(u_rune.size, vec2<f32>(32.0, 32.0));
    let px = in.uv * sz;

    var rgb = base_col;

    let p1 = (in.uv - vec2<f32>(0.24, 0.18)) * vec2<f32>(1.25, 1.55);
    let glow1 = exp(-dot(p1, p1) * 2.2);
    let p2 = (in.uv - vec2<f32>(0.78, 0.72)) * vec2<f32>(1.15, 1.55);
    let glow2 = exp(-dot(p2, p2) * 2.5);

    if (is_dark > 0.5) {
        rgb = mix(rgb, glow1_col, glow1 * 0.055);
        rgb = mix(rgb, glow2_col, glow2 * 0.045);
    } else {
        rgb = mix(rgb, glow1_col, glow1 * 0.035);
        rgb = mix(rgb, glow2_col, glow2 * 0.025);
    }

    let spacing = 32.0;
    let cell = fract(px / spacing) * spacing - vec2<f32>(spacing * 0.5);
    let dot_d = length(cell);
    let dot_mask = 1.0 - smoothstep(0.60, 1.30, dot_d);
    rgb = mix(rgb, dot_col, dot_mask * mix(0.11, 0.08, is_dark));

    return rune_from_srgb(vec4<f32>(clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0));
}
