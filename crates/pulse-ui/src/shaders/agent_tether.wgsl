// Quadratic Bézier curve shader supporting 3 telemetry modes:
// - mode 0.0: Smooth glowing agent -> file energy tether
// - mode 1.0: Urgent thrash-stutter agent -> file tether (rapid double-cadence pulse)
// - mode 2.0: Whisper-thin dotted violet harmonic clone chord between twin file orbs
@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let sz = max(u_rune.size, vec2<f32>(8.0, 8.0));
    let p0 = vec2<f32>(rune_param(0u), rune_param(1u)) * sz;
    let p1 = vec2<f32>(rune_param(2u), rune_param(3u)) * sz;
    let p2 = vec2<f32>(rune_param(4u), rune_param(5u)) * sz;
    let tint = vec3<f32>(rune_param(6u), rune_param(7u), rune_param(8u));
    let intensity = rune_param(9u);
    let animated = rune_param(10u);
    let mode = rune_param(11u);
    let tension = clamp(rune_param(12u), 0.0, 1.0);
    let release_t = rune_param(13u);

    let px = in.uv * sz;

    var best_d2 = 1e18;
    var best_t = 0.0;
    var prev = p0;
    for (var i = 1; i <= 18; i = i + 1) {
        let t = f32(i) / 18.0;
        let inv = 1.0 - t;
        let curr = inv * inv * p0 + 2.0 * inv * t * p1 + t * t * p2;
        let seg = curr - prev;
        let len2 = max(dot(seg, seg), 0.0001);
        let h = clamp(dot(px - prev, seg) / len2, 0.0, 1.0);
        let diff = px - (prev + seg * h);
        let d2 = dot(diff, diff);
        if (d2 < best_d2) {
            best_d2 = d2;
            best_t = (f32(i - 1) + h) / 18.0;
        }
        prev = curr;
    }
    if (best_d2 > 225.0) {
        return vec4<f32>(0.0);
    }
    let best_d = sqrt(best_d2);

    let end_fade = smoothstep(0.0, 0.08, best_t) * smoothstep(1.0, 0.90, best_t);

    if (mode > 1.5) {
        // Dotted harmonic clone chord; tightens into a luminous elastic rubber band under tension
        // and smoothly relaxes on GPU after release without 1-frame snapping.
        let eff_tension = tension * select(1.0, exp(-max(u_rune.time - release_t, 0.0) * 6.5), release_t >= 0.0);
        let chord_len = max(length(p1 - p0) + length(p2 - p1), 24.0);
        let pitch = mix(11.0, 18.0, eff_tension);
        let phase = select(0.0, u_rune.time * 7.5, animated > 0.5);
        let dots = smoothstep(0.15, 0.65, sin(best_t * chord_len / pitch * 6.2831853 - phase));
        let dot_blend = mix(0.28 + 0.72 * dots, 0.80 + 0.20 * dots, eff_tension);
        let thickness = mix(1.10, 2.15, eff_tension);
        let line = exp(-pow(best_d / thickness, 2.0)) * dot_blend;
        let aura = exp(-best_d * mix(0.36, 0.22, eff_tension)) * mix(0.18, 0.44, eff_tension);
        let alpha = clamp((line + aura) * end_fade * intensity, 0.0, 0.96);
        let col = mix(tint, vec3<f32>(0.96, 0.88, 1.0), eff_tension * 0.46);
        return rune_from_srgb(vec4<f32>(clamp(col, vec3<f32>(0.0), vec3<f32>(1.0)), alpha));
    }

    let core = exp(-pow(best_d / 1.15, 2.0)) * 0.62;
    let aura = exp(-best_d * 0.32) * 0.24;

    var packet = 0.0;
    if (animated > 0.5) {
        let speed = select(0.62, 1.35, mode > 0.5);
        let ph1 = fract(u_rune.time * speed);
        let ph2 = fract(u_rune.time * speed + select(0.50, 0.33, mode > 0.5));
        let k1 = exp(-pow((best_t - ph1) / 0.075, 2.0));
        let k2 = exp(-pow((best_t - ph2) / 0.075, 2.0));
        packet = (k1 + k2) * exp(-pow(best_d / 2.6, 2.0)) * 0.95;
    }

    let alpha = clamp((core + aura + packet) * end_fade * intensity, 0.0, 0.95);
    let col = mix(tint, vec3<f32>(1.0, 0.99, 0.95), clamp(packet * 0.72, 0.0, 0.80));
    return rune_from_srgb(vec4<f32>(clamp(col, vec3<f32>(0.0), vec3<f32>(1.0)), alpha));
}
