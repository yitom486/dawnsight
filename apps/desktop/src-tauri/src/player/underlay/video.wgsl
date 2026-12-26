// Fullscreen video quad with aspect-ratio letterboxing and GPU YUV->RGB conversion.

struct Uniforms {
    // (scale_x, scale_y): NDC extent of fitted video quad inside viewport
    scale: vec2<f32>,
    // mode: 0 = BGRA, 1 = YUV planar, 2 = Monochrome (I400)
    mode: u32,
    // matrix: 0 = BT.709, 1 = BT.601, 2 = BT.2020
    matrix: u32,
    // full_range: 0 = limited (16..235), 1 = full (0..255)
    full_range: u32,
    // srgb_output: 1 when swapchain texture is *Srgb (convert sRGB -> linear)
    srgb_output: u32,
    _pad: vec2<u32>,
    size: vec2<u32>,
    offsets: vec2<u32>,
    pitches: vec2<u32>,
    _reserved: vec2<u32>,
}

@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var s_linear: sampler;
@group(0) @binding(2) var t_y: texture_2d<f32>;
@group(0) @binding(3) var t_u: texture_2d<f32>;
@group(0) @binding(4) var t_v: texture_2d<f32>;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VsOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 1.0, -1.0),
        vec2<f32>( 1.0,  1.0),
        vec2<f32>(-1.0, -1.0),
        vec2<f32>( 1.0,  1.0),
        vec2<f32>(-1.0,  1.0),
    );
    var uvs = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0),
        vec2<f32>(0.0, 0.0),
    );
    let p = corners[idx] * u.scale;
    var out: VsOut;
    out.pos = vec4<f32>(p.x, p.y, 0.0, 1.0);
    out.uv = uvs[idx];
    return out;
}

fn srgb_to_linear_channel(c: f32) -> f32 {
    if c <= 0.04045 {
        return c / 12.92;
    }
    return pow((c + 0.055) / 1.055, 2.4);
}

fn srgb_to_linear(rgb: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        srgb_to_linear_channel(rgb.r),
        srgb_to_linear_channel(rgb.g),
        srgb_to_linear_channel(rgb.b),
    );
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    var rgb: vec3<f32>;
    if u.mode == 0u {
        rgb = textureSample(t_y, s_linear, in.uv).rgb;
    } else {
        var y = textureSample(t_y, s_linear, in.uv).r;
        var cb = 0.0;
        var cr = 0.0;
        if u.mode == 1u {
            cb = textureSample(t_u, s_linear, in.uv).r;
            cr = textureSample(t_v, s_linear, in.uv).r;
            if u.full_range == 0u {
                y = (y - (16.0 / 255.0)) * (255.0 / 219.0);
                cb = (cb - (128.0 / 255.0)) * (255.0 / 224.0);
                cr = (cr - (128.0 / 255.0)) * (255.0 / 224.0);
            } else {
                cb = cb - (128.0 / 255.0);
                cr = cr - (128.0 / 255.0);
            }
        } else {
            if u.full_range == 0u {
                y = (y - (16.0 / 255.0)) * (255.0 / 219.0);
            }
        }

        rgb = convert_yuv(y, cb, cr);
    }

    return output_color(rgb);
}

fn convert_yuv(y: f32, cb: f32, cr: f32) -> vec3<f32> {
    var rgb: vec3<f32>;
    if u.matrix == 1u {
        // BT.601
        rgb = vec3<f32>(
            y + 1.402 * cr,
            y - 0.344136 * cb - 0.714136 * cr,
            y + 1.772 * cb,
        );
    } else if u.matrix == 2u {
        // BT.2020
        rgb = vec3<f32>(
            y + 1.4746 * cr,
            y - 0.164553 * cb - 0.571353 * cr,
            y + 1.8814 * cb,
        );
    } else {
        // BT.709 (default HD)
        rgb = vec3<f32>(
            y + 1.5748 * cr,
            y - 0.187324 * cb - 0.468124 * cr,
            y + 1.8556 * cb,
        );
    }
    return clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0));
}

fn output_color(value: vec3<f32>) -> vec4<f32> {
    var rgb = value;
    if u.srgb_output == 1u {
        rgb = srgb_to_linear(rgb);
    }
    return vec4<f32>(rgb, 1.0);
}
