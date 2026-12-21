// Sweeping radar reticle for the calm live-listening empty state (synced to Monokai Pro).
@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let active = rune_param(0u);
    let base_col = vec3<f32>(rune_param(1u), rune_param(2u), rune_param(3u));
    let tint = vec3<f32>(rune_param(4u), rune_param(5u), rune_param(6u));

    let p = (in.uv - vec2<f32>(0.5, 0.5)) * 2.0;
    let d = length(p);
    let body_r = 0.82;
    let aa = 0.014;

    let body_mask = 1.0 - smoothstep(body_r - aa, body_r + aa, d);
    let grad = clamp(1.0 - d / body_r, 0.0, 1.0);
    var rgb = mix(base_col, tint, 0.08 + 0.14 * grad);

    let r1 = exp(-pow((d - 0.52) / 0.012, 2.0)) * 0.35;
    let r2 = exp(-pow((d - 0.28) / 0.012, 2.0)) * 0.25;
    let rim = smoothstep(body_r - 0.032, body_r - 0.004, d) * body_mask;
    rgb = mix(rgb, tint, clamp(rim * 0.80 + r1 + r2, 0.0, 1.0));

    var ripple = 0.0;
    if (active > 0.5) {
        let ang = atan2(p.y, p.x);
        let sweep = fract((ang / 6.2831853) - u_rune.time * 0.28);
        let wedge = pow(1.0 - sweep, 6.0) * body_mask * 0.34;
        rgb = rgb + tint * wedge;

        let phase = fract(u_rune.time * 0.38);
        let ring_r = mix(body_r - 0.02, 0.99, phase);
        ripple = exp(-pow((d - ring_r) / 0.032, 2.0)) * (1.0 - phase) * 0.68;
    }

    let halo = exp(-max(d - body_r, 0.0) * 14.0) * 0.22 * smoothstep(1.0, body_r, d);
    let body_a = body_mask * 0.92;
    let glow_a = clamp(halo + ripple, 0.0, 0.85) * (1.0 - body_mask);
    let out_a = clamp(body_a + glow_a, 0.0, 1.0);
    let out_rgb = select(tint, (rgb * body_a + tint * glow_a) / max(out_a, 0.0001), body_a > 0.001);
    return rune_from_srgb(vec4<f32>(clamp(out_rgb, vec3<f32>(0.0), vec3<f32>(1.0)), out_a));
}
