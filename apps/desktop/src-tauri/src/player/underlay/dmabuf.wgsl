// Appended to video.wgsl only on the Linux storage-buffer path.
@group(0) @binding(5) var<storage, read> pixels: array<u32>;

fn component(pos: vec2<u32>, channel: u32) -> f32 {
    let plane = min(channel, 1u);
    let pixel = select(pos.x, pos.x * 2u + channel - 1u, channel != 0u);
    let step = select(1u, 2u, u.mode == 4u);
    let addr = u.offsets[plane] + pos.y * u.pitches[plane] + pixel * step;
    let bits = pixels[addr / 4u] >> ((addr % 4u) * 8u);
    // P010 stores ten valid bits in the high bits of each little-endian sample.
    return select(f32(bits & 255u), f32((bits >> 6u) & 1023u), u.mode == 4u);
}

fn sample_plane(uv: vec2<f32>, channel: u32) -> f32 {
    let dims = select(u.size, (u.size + vec2<u32>(1u)) / 2u, channel != 0u);
    let point = clamp(uv * vec2<f32>(dims) - 0.5, vec2<f32>(0.0), vec2<f32>(dims) - 1.0);
    let low = vec2<u32>(point);
    let high = min(low + vec2<u32>(1u), dims - vec2<u32>(1u));
    let f = fract(point);
    let a = mix(component(low, channel), component(vec2<u32>(high.x, low.y), channel), f.x);
    let b = mix(component(vec2<u32>(low.x, high.y), channel), component(high, channel), f.x);
    return mix(a, b, f.y);
}

@fragment
fn fs_dmabuf(in: VsOut) -> @location(0) vec4<f32> {
    let factor = select(1.0, 4.0, u.mode == 4u);
    let peak = select(255.0, 1023.0, u.mode == 4u);
    let limited = u.full_range == 0u;
    let y = (sample_plane(in.uv, 0u) - select(0.0, 16.0 * factor, limited)) / select(peak, 219.0 * factor, limited);
    let uv = (vec2<f32>(sample_plane(in.uv, 1u), sample_plane(in.uv, 2u)) - 128.0 * factor) / select(peak, 224.0 * factor, limited);
    return output_color(convert_yuv(y, uv.x, uv.y));
}
