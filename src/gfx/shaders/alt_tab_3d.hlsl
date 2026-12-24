cbuffer CardCB : register(b0)
{
    row_major float4x4 mvp;
    // x: card_aspect (w/h), y: brightness, z: focus (0..1), w: alpha
    float4 params0;
    // x: has_texture (>0.5), y: pass_mode (0.0 = main, 1.0 = reflection, 2.0 = drop shadow), z: card_w_px, w: corner_radius_uv
    float4 params1;
    // x: is_liquid (>0.5), y: glass_frost (0..1), z: glass_dispersion (0..1.5), w: is_fallback (>0.5)
    float4 params2;
};

Texture2D<float4> card_tex : register(t0);
SamplerState card_samp : register(s0);

struct VSOut
{
    float4 pos : SV_POSITION;
    float2 uv  : TEXCOORD0;
};

VSOut VSMain(uint vid : SV_VertexID)
{
    // Two triangles forming a unit quad [-0.5 .. 0.5] in local X/Y
    static const float2 kQuad[6] = {
        float2(-0.5,  0.5),
        float2( 0.5,  0.5),
        float2(-0.5, -0.5),
        float2( 0.5,  0.5),
        float2( 0.5, -0.5),
        float2(-0.5, -0.5)
    };

    float2 local_xy = kQuad[vid];
    VSOut o;
    o.pos = mul(mvp, float4(local_xy, 0.0, 1.0));
    o.uv  = float2(local_xy.x + 0.5, 0.5 - local_xy.y);
    return o;
}

float rounded_box_sdf(float2 p, float2 half_ext, float radius)
{
    float2 q = abs(p) - (half_ext - radius);
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - radius;
}

float4 PSMain(VSOut i) : SV_TARGET
{
    float aspect = max(params0.x, 0.1);
    float brightness = params0.y;
    float focus = params0.z;
    float card_alpha = params0.w;

    float has_tex = params1.x;
    float is_refl = params1.y;
    float card_w_px = max(params1.z, 64.0);
    float radius = params1.w;

    bool is_liquid = params2.x > 0.5;
    float glass_frost = saturate(params2.y);
    float glass_dispersion = clamp(params2.z, 0.0, 1.5);
    bool is_fallback = params2.w > 0.5;

    // Aspect-normalized rounded-rectangle SDF clipping in UV space
    float2 p = (i.uv - 0.5) * float2(aspect, 1.0);
    float2 half_ext = float2(0.5 * aspect, 0.5);
    float sdf = rounded_box_sdf(p, half_ext, radius);

    // Drop shadow pass (params1.y > 1.5): soft dark rounded-rect ambient shadow, zero texture sampling
    if (is_refl > 1.5)
    {
        float shadow_a = saturate(smoothstep(0.08, -0.04, sdf) * 0.58 * card_alpha);
        return float4(0.0, 0.0, 0.0, shadow_a);
    }

    float aa = max(fwidth(sdf), 0.0014);
    float shape_alpha = 1.0 - smoothstep(-aa, aa, sdf);
    if (shape_alpha <= 0.001 || card_alpha <= 0.001)
    {
        return float4(0.0, 0.0, 0.0, 0.0);
    }

    float2 sample_uv = (is_refl > 0.5) ? float2(i.uv.x, 1.0 - i.uv.y) : i.uv;

    float3 surface_rgb;
    if (has_tex > 0.5)
    {
        surface_rgb = card_tex.Sample(card_samp, sample_uv).rgb;
    }
    else if (is_liquid)
    {
        // Translucent crystal-slate gradient card for Liquid Glass fallback
        float grad = 1.0 - sample_uv.y;
        float3 top_glass = float3(0.110, 0.133, 0.188);
        float3 bot_glass = float3(0.071, 0.086, 0.125);
        surface_rgb = lerp(bot_glass, top_glass, grad);
        float center_sheen = exp(-dot(sample_uv - float2(0.5, 0.36), sample_uv - float2(0.5, 0.36)) * 4.5);
        surface_rgb += float3(0.032, 0.040, 0.056) * center_sheen;
    }
    else
    {
        // Sleek smoked-obsidian gradient card (0.09, 0.095, 0.11) for minimized/protected windows
        float grad = 1.0 - sample_uv.y;
        float3 top_obsidian = float3(0.115, 0.120, 0.138);
        float3 bot_obsidian = float3(0.068, 0.072, 0.085);
        surface_rgb = lerp(bot_obsidian, top_obsidian, grad);
        float center_sheen = exp(-dot(sample_uv - float2(0.5, 0.38), sample_uv - float2(0.5, 0.38)) * 5.0);
        surface_rgb += float3(0.022, 0.024, 0.028) * center_sheen;
    }

    // Subtle dark inner vignette + soft bottom grounding
    float2 centered = i.uv - 0.5;
    float vig = 1.0 - (is_liquid ? 0.09 : 0.14) * dot(centered, centered) * 2.0;
    float bottom_ground = (is_refl < 0.5) ? (1.0 - (is_liquid ? 0.06 : 0.10) * smoothstep(0.86, 1.0, i.uv.y)) : 1.0;
    surface_rgb *= saturate(vig) * bottom_ground * brightness;

    // Apple / ChalzDock specular edge (Liquid Glass vs Smoked Obsidian)
    if (is_refl < 0.5)
    {
        float px_uv = max(fwidth(sdf), aspect / card_w_px);
        if (is_liquid)
        {
            float rim_px = (focus > 0.5) ? 1.6 : 1.0;
            float rim_w = max(rim_px * px_uv, 0.0024);
            float inner = smoothstep(-rim_w - aa, -rim_w + aa, sdf);
            float rim_mask = shape_alpha * inner;

            float top_sheen = smoothstep(0.18, 0.0, i.uv.y);
            float top_highlight = smoothstep(0.68, 0.0, i.uv.y);
            float3 pearl = float3(0.95, 0.965, 0.99);

            // Subtle monochrome-first pearlescent chromatic dispersion glint along rounded corners
            float2 corner_dist = abs(p) - (half_ext - radius);
            float corner_weight = smoothstep(0.0, max(radius * 0.65, 0.004), min(max(corner_dist.x, 0.0), max(corner_dist.y, 0.0)));
            float disp_phase = sin(p.x * 18.0 + p.y * 14.0);
            float3 disp_tint = float3(0.035 * disp_phase, 0.015 * cos(p.x * 14.0), -0.040 * disp_phase) * (glass_dispersion * corner_weight);

            if (focus > 0.5)
            {
                surface_rgb += pearl * (0.075 * top_sheen * saturate(focus));
                float3 focused_rim = saturate(lerp(float3(0.93, 0.95, 0.99), float3(1.0, 1.0, 1.0), top_highlight) + disp_tint);
                surface_rgb = lerp(surface_rgb, focused_rim, rim_mask * (0.72 + 0.22 * top_highlight) * saturate(focus));
            }
            else
            {
                surface_rgb += pearl * (0.025 * top_sheen * brightness);
                float3 side_rim = saturate(float3(0.87, 0.90, 0.95) + disp_tint * 0.65) * (0.58 + 0.42 * brightness);
                surface_rgb = lerp(surface_rgb, side_rim, rim_mask * 0.18);
            }
        }
        else
        {
            float rim_px = (focus > 0.5) ? 1.6 : 1.0;
            float rim_w = max(rim_px * px_uv, 0.0024);
            float inner = smoothstep(-rim_w - aa, -rim_w + aa, sdf);
            float rim_mask = shape_alpha * inner;
            float3 platinum = float3(0.894, 0.894, 0.906);

            if (focus > 0.5)
            {
                surface_rgb += platinum * (0.06 * smoothstep(0.14, 0.0, i.uv.y) * saturate(focus));
                surface_rgb = lerp(surface_rgb, float3(0.97, 0.98, 1.0), rim_mask * 0.92 * saturate(focus));
            }
            else
            {
                float3 subtle_rim = platinum * brightness;
                surface_rgb = lerp(surface_rgb, subtle_rim, rim_mask * 0.18);
            }
        }
    }

    // Soft ambient contact shadow + mirror floor reflection fade (0.30 * exp(-3.4 * uv.y))
    float refl_fade = 1.0;
    if (is_refl > 0.5)
    {
        float contact_shadow = 1.0 - 0.35 * exp(-i.uv.y * 45.0);
        surface_rgb *= contact_shadow;
        refl_fade = 0.30 * exp(-3.4 * i.uv.y) * saturate(1.0 - i.uv.y * 1.12);
    }

    float fallback_alpha = (is_liquid && is_fallback) ? (0.84 + 0.12 * glass_frost) : 1.0;
    float final_alpha = saturate(shape_alpha * card_alpha * refl_fade * fallback_alpha);
    return float4(saturate(surface_rgb) * final_alpha, final_alpha);
}
