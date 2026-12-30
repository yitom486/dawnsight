// The presenter supplies a viewport clipped to the subtitle crop.
struct Vertex {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
}
@group(0) @binding(0) var img: texture_2d<f32>;
@group(0) @binding(1) var linear_sampler: sampler;

@vertex fn vertex(@builtin(vertex_index) i: u32) -> Vertex {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return Vertex(vec4<f32>(uv * vec2<f32>(2., -2.) + vec2<f32>(-1., 1.), 0., 1.), uv);
}

@fragment fn display_rgb(v: Vertex) -> @location(0) vec4<f32> {
    return textureSample(img, linear_sampler, v.uv);
}

@fragment fn linear_rgb(v: Vertex) -> @location(0) vec4<f32> {
    let p = textureSample(img, linear_sampler, v.uv);
    let c = p.rgb / max(p.a, 0.00001);
    let linear = select(c / 12.92, pow((c + 0.055) / 1.055, vec3<f32>(2.4)), c > vec3<f32>(0.04045));
    return vec4<f32>(linear * p.a, p.a);
}
