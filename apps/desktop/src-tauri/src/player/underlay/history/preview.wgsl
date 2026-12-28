// Average the video texture over the source rectangle of each 64 x 36 cell.
@group(0) @binding(0) var src: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4f {
    let positions = array<vec2f, 6>(
        vec2f(-1, -1), vec2f(1, -1), vec2f(1, 1),
        vec2f(-1, -1), vec2f(1, 1), vec2f(-1, 1),
    );
    return vec4f(positions[index], 0, 1);
}

@fragment
fn reduce(@builtin(position) p: vec4f) -> @location(0) vec4f {
    let scale = vec2f(textureDimensions(src)) / vec2f(64, 36);
    let start = vec2u(round(floor(p.xy) * scale));
    let end = vec2u(round((floor(p.xy) + 1.0) * scale));
    var sum = vec3f(0.0);
    for (var y = start.y; y < end.y; y++) {
        for (var x = start.x; x < end.x; x++) {
            sum += textureLoad(src, vec2u(x, y), 0).rgb;
        }
    }
    let size = end - start;
    return vec4f(sum / f32(size.x * size.y), 1.0);
}
