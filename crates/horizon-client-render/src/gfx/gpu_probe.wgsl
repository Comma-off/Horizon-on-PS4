// The PS4's test for what stops its graphics chip (gpu_probe.rs): fragment shaders for `vs_sky`,
// each with one more part of entity.wgsl's `fs_sky_celestial`.

// entity.wgsl's Globals by 16-byte row.
@group(0) @binding(0) var<uniform> rows: array<vec4<f32>, 69>;
@group(0) @binding(1) var atlas: texture_2d<f32>;
@group(0) @binding(2) var atlas_sampler: sampler;
@group(0) @binding(3) var lightmap: texture_2d<f32>;
@group(0) @binding(4) var lightmap_sampler: sampler;

// What the celestial pass's own fragment shader reads of entity.wgsl's `Out`, and the fog distance
// its untaken branches do.
struct Sky {
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) fog_distance: vec2<f32>,
    @location(9) light_color: vec4<f32>,
    @location(4) @interpolate(flat) overlay: u32,
    @location(13) @interpolate(flat) tier: u32,
}
// `fract` keeps the driver from adding the values up in the vertex stage.
fn values(in: Sky) -> vec4<f32> {
    return fract(in.color) + fract(in.light_color * 1.3) + fract(vec4(in.uv, in.fog_distance))
        + fract(vec4(f32(in.overlay), f32(in.tier), 0.0, 0.0) * 1.7);
}
fn faint(v: vec4<f32>) -> vec4<f32> {
    return vec4(v.rgb / 512.0, 0.0);
}
@fragment fn fs_values(in: Sky) -> @location(0) vec4<f32> {
    return faint(values(in));
}
@fragment fn fs_uniform(in: Sky) -> @location(0) vec4<f32> {
    return faint(values(in) + fract(rows[5] + rows[68]));
}
@fragment fn fs_branch(in: Sky) -> @location(0) vec4<f32> {
    if in.overlay == 37u {
        return faint(in.color * fract(rows[5].x + in.fog_distance.x));
    }
    return faint(values(in));
}
@fragment fn fs_small_texture(in: Sky) -> @location(0) vec4<f32> {
    return faint(values(in) + textureSampleLevel(lightmap, lightmap_sampler, in.uv, 0.0));
}
@fragment fn fs_atlas_load(in: Sky) -> @location(0) vec4<f32> {
    return faint(values(in) + textureLoad(atlas, vec2<i32>(in.uv * 4096.0), 0));
}
@fragment fn fs_atlas_level(in: Sky) -> @location(0) vec4<f32> {
    return faint(values(in) + textureSampleLevel(atlas, atlas_sampler, in.uv, 0.0));
}
@fragment fn fs_atlas_sample(in: Sky) -> @location(0) vec4<f32> {
    return faint(values(in) + textureSample(atlas, atlas_sampler, in.uv));
}
