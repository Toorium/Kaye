// Viewport shaders. Output is linear; the target view applies sRGB encoding.

struct Globals {
    view_proj: mat4x4<f32>,
    inv_view_proj: mat4x4<f32>,
    shadow_matrix: mat4x4<f32>,
    eye: vec4<f32>,
    // x: grid height, y: grid fade distance, z: 1 when shaded, w: 1 with shadows
    params: vec4<f32>,
    // xyz: direction toward the sun, w: shadow softness in map texels
    sun_dir: vec4<f32>,
    // rgb: sun light, w: how dark shadows get
    sun_color: vec4<f32>,
    // rgb: ambient from above, w: 1 when the floor catches shadows
    sky: vec4<f32>,
    // rgb: ambient from below, w: world distance receivers are pushed off themselves
    ground: vec4<f32>,
    // rgb: background at the top, w: background alpha
    background_top: vec4<f32>,
    // rgb: background at the bottom, w: grid opacity
    background_bottom: vec4<f32>,
    // rgb: grid lines, w: size of one shadow map texel in uv
    grid_color: vec4<f32>,
    // xy: how far the grid has moved along x and z, z: 1 while it does
    floor: vec4<f32>,
    // Accustomed only. x: 1 while it's on, y: exposure, z and w: how much the sky lights
    // things and shows in them
    acc: vec4<f32>,
    // rgb: light from all around
    acc_ambient: vec4<f32>,
    // rgb: light on what faces away from the sun
    acc_away: vec4<f32>,
    // rgb: the air's color, w: how thick it is
    acc_air: vec4<f32>,
    // x: how many lights, y: 1 to show the sky
    acc_more: vec4<f32>,
    // rgb: the sky's light on what faces down, sideways and up
    acc_around: array<vec4<f32>, 3>,
    // rgb: the sky's colors at `SKY_HEIGHTS`
    acc_sky: array<vec4<f32>, 9>,
    lights: array<Light, 16>,
    // What a camera's effects come to. x: 1 while there are any, y and z: how far Blur and
    // Bloom spread in pixels, w: 1 for Retro
    look: vec4<f32>,
    // Brightness, contrast and saturation
    look_color: vec4<f32>,
    // rgb: the tint, w: 1 when colors have been fitted to the screen as Roblox does
    look_tint: vec4<f32>,
    // Bloom's strength and threshold, then Sun Rays' strength and spread
    look_light: vec4<f32>,
    // How far away is sharp, how far either side of that, and how blurred nearer and further is
    look_focus: vec4<f32>,
    // xy: where the sun is in the picture, z: 1 when it's ahead, w: a pixel of a screen 764 high
    look_sun: vec4<f32>,
    // x: 1 with Depth of Field
    look_more: vec4<f32>,
};

struct Light {
    // xyz: where it is, w: how far it reaches
    pos: vec4<f32>,
    // rgb: its light, w: how far the face it shines from goes
    color: vec4<f32>,
    // xyz: which way it shines, w: the cosine of half its angle, or -1 for every way
    dir: vec4<f32>,
};

@group(0) @binding(0) var<uniform> g: Globals;
@group(0) @binding(1) var shadow_map: texture_depth_2d;
@group(0) @binding(2) var shadow_sampler: sampler_comparison;

// The texture on what's being drawn. Parts with none get one clear pixel, so their own
// color shows, which is also what clear parts of a real texture do in Roblox.
@group(1) @binding(0) var part_texture: texture_2d<f32>;
@group(1) @binding(1) var part_sampler: sampler;

// Roblox's material pictures, one slot each: colors (whose alpha says where the part's
// own color tints them), and normal maps.
@group(0) @binding(4) var material_colors: texture_2d_array<f32>;
@group(0) @binding(5) var material_normals: texture_2d_array<f32>;
@group(0) @binding(6) var material_sampler: sampler;
@group(0) @binding(7) var material_rough: texture_2d_array<f32>;
@group(0) @binding(8) var material_metal: texture_2d_array<f32>;

// ---- Shadows ---------------------------------------------------------------

// How lit a point is, from 0 in full shadow to 1 in full sun. Averaging a small
// disc of samples gives the soft edge Roblox shadows have.
fn sunlight(world: vec3<f32>, normal: vec3<f32>) -> f32 {
    if (g.params.w < 0.5) {
        return 1.0;
    }
    var lift = g.ground.w;
    if (g.acc.x > 0.5) {
        // A wide edge would reach a slanted surface's own nearer side, so it's lifted by as much.
        let facing = dot(normal, g.sun_dir.xyz);
        lift *= 1.0 + g.sun_dir.w * sqrt(max(1.0 - facing * facing, 0.0)) / 1.5;
    }
    let lifted = world + normal * lift;
    let clip = g.shadow_matrix * vec4<f32>(lifted, 1.0);
    let uv = clip.xy * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5, 0.5);
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 || clip.z > 1.0) {
        return 1.0;
    }
    const OFFSETS = array<vec2<f32>, 13>(
        vec2<f32>(0.0, 0.0),
        vec2<f32>(0.53, 0.13), vec2<f32>(-0.13, 0.53), vec2<f32>(-0.53, -0.13), vec2<f32>(0.13, -0.53),
        vec2<f32>(0.71, 0.71), vec2<f32>(-0.71, 0.71), vec2<f32>(-0.71, -0.71), vec2<f32>(0.71, -0.71),
        vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0), vec2<f32>(-1.0, 0.0), vec2<f32>(0.0, -1.0),
    );
    let radius = g.sun_dir.w * g.grid_color.w;
    var total = 0.0;
    if (g.acc.x > 0.5) {
        // Roblox's shadows fade over a set distance, which can be many texels, so this takes more
        // samples in a spiral, turned differently at every point so no rings show.
        let turn = fract(sin(dot(floor(world * 97.0), vec3<f32>(12.9898, 78.233, 37.719))) * 43758.547) * 6.2831853;
        for (var i = 0; i < 32; i++) {
            let angle = turn + f32(i) * 2.3999632;
            let spread = sqrt((f32(i) + 0.5) / 32.0) * radius;
            total += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + vec2<f32>(cos(angle), sin(angle)) * spread, clip.z);
        }
        return total / 32.0;
    }
    for (var i = 0; i < 13; i++) {
        total += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + OFFSETS[i] * radius, clip.z);
    }
    return total / 13.0;
}

@vertex
fn vs_shadow(v: VertexIn) -> @builtin(position) vec4<f32> {
    let world = v.m0 * v.pos.x + v.m1 * v.pos.y + v.m2 * v.pos.z + v.m3;
    return g.shadow_matrix * world;
}

// ---- Accustomed ------------------------------------------------------------

const SKY_HEIGHTS = array<f32, 9>(-0.342, -0.174, -0.052, 0.0, 0.052, 0.174, 0.342, 0.574, 0.819);

// The sky's light from one way, before exposure.
fn sky(dir: vec3<f32>) -> vec3<f32> {
    var color = g.acc_sky[0].rgb;
    for (var i = 1; i < 9; i++) {
        let low = SKY_HEIGHTS[i - 1];
        color = mix(color, g.acc_sky[i].rgb, clamp((dir.y - low) / (SKY_HEIGHTS[i] - low), 0.0, 1.0));
    }
    return color;
}

// What the sky puts on something white that faces this way.
fn sky_around(up: f32) -> vec3<f32> {
    let t = min(abs(up) * 1.25, 1.0);
    return mix(g.acc_around[1].rgb, select(g.acc_around[0].rgb, g.acc_around[2].rgb, up > 0.0), t);
}

fn sun_disc(dir: vec3<f32>) -> vec3<f32> {
    let near = dot(dir, g.sun_dir.xyz);
    return g.sun_color.rgb * (smoothstep(0.99955, 0.9997, near) * 4.0 + pow(max(near, 0.0), 900.0) * 0.6) * smoothstep(-0.02, 0.02, dir.y);
}

// The same sky, blurred as a rough surface would show it.
fn sky_rough(dir: vec3<f32>, rough: f32) -> vec3<f32> {
    let average = sky_around(dir.y);
    // Below, there's ground to show, which is darker than the haze over it.
    return mix(sky(dir), average, smoothstep(0.0, 0.7, rough)) * mix(1.0, 0.4, smoothstep(0.0, 0.3, -dir.y));
}

// Brings light of any strength down to what a screen can show, bright parts gently.
fn tone(light: vec3<f32>) -> vec3<f32> {
    var x = max(light * g.acc.y, vec3<f32>(0.0));
    x *= 1.0 + 0.47 * max(x - 0.3, vec3<f32>(0.0));
    return clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), vec3<f32>(0.0), vec3<f32>(1.0));
}

// How much of one light a surface sends to the eye: its own color spread every way, and a
// shine that's tight on smooth things and wide on rough ones.
fn reflect_light(n: vec3<f32>, v: vec3<f32>, l: vec3<f32>, albedo: vec3<f32>, f0: vec3<f32>, rough: f32) -> vec3<f32> {
    let nl = max(dot(n, l), 0.0);
    let nv = max(dot(n, v), 1e-3);
    let h = normalize(v + l);
    let nh = max(dot(n, h), 0.0);
    let a = max(rough * rough, 0.02);
    let a2 = a * a;
    let d = nh * nh * (a2 - 1.0) + 1.0;
    let k = a * 0.5;
    let visible = 0.25 / ((nl * (1.0 - k) + k) * (nv * (1.0 - k) + k));
    let fresnel = f0 + (1.0 - f0) * pow(1.0 - max(dot(v, h), 0.0), 5.0);
    return (albedo + fresnel * min(a2 / (d * d) * visible, 40.0)) * nl;
}

fn accustomed_light(n: vec3<f32>, v: vec3<f32>, world: vec3<f32>, color: vec3<f32>, rough_in: f32, metal: f32) -> vec3<f32> {
    let rough = clamp(rough_in, 0.05, 1.0);
    let albedo = color * (1.0 - metal);
    let f0 = mix(vec3<f32>(0.04), color, metal);

    let facing = dot(n, g.sun_dir.xyz);
    var lit = 0.0;
    if (facing > 0.0) {
        lit = sunlight(world, n);
    }
    var light = reflect_light(n, v, g.sun_dir.xyz, albedo, f0, rough) * g.sun_color.rgb * lit;

    let ambient = g.acc_ambient.rgb + sky_around(n.y) * g.acc.z + g.acc_away.rgb * max(-facing, 0.0);
    // Without the sky's own light metal would be black, so it keeps some of its color.
    light += ambient * (albedo + color * metal * (1.0 - g.acc.w) * 0.6);

    // The sky showing in it, by a fit of how much a surface this rough sends back (Karis).
    let nv = max(dot(n, v), 0.0);
    let r = rough * vec4<f32>(-1.0, -0.0275, -0.572, 0.022) + vec4<f32>(1.0, 0.0425, 1.04, -0.04);
    let a004 = min(r.x * r.x, exp2(-9.28 * nv)) * r.x + r.y;
    let fit = vec2<f32>(-1.04, 1.04) * a004 + r.zw;
    light += sky_rough(reflect(-v, n), rough) * (f0 * fit.x + fit.y) * mix(0.6, 1.0, metal) * g.acc.w;

    for (var i = 0; i < i32(g.acc_more.x); i++) {
        let lamp = g.lights[i];
        let away = lamp.pos.xyz - world;
        // From all over a face, light comes from its nearest part.
        let dist = max(length(away) - lamp.color.w, 0.0);
        if (dist >= lamp.pos.w) {
            continue;
        }
        let l = normalize(away + vec3<f32>(0.0, 1e-5, 0.0));
        // It's even up close and fades in a straight line, and reaches a little round corners.
        var strength = min(0.65, 0.88 * (1.15 - dist / lamp.pos.w)) * smoothstep(1.0, 0.93, dist / lamp.pos.w);
        if (lamp.dir.w > -0.5) {
            strength *= smoothstep(lamp.dir.w - 0.05, min(lamp.dir.w + 0.12, 1.0), dot(-l, lamp.dir.xyz));
        }
        light += reflect_light(n, v, l, albedo, f0, rough) / max(dot(n, l), 0.25) * lamp.color.rgb * strength;
    }

    // The air between, which hardly shows at the size of a rig.
    let thick = 1.0 - exp(-distance(world, g.eye.xyz) * g.acc_air.w * g.acc_air.w * 0.0044);
    return mix(light, sky(normalize(world - g.eye.xyz) * vec3<f32>(1.0, 0.0, 1.0)), thick);
}

// Neon by itself on black, for `fs_blur` to spread into a glow.
@fragment
fn fs_glow(in: VertexOut) -> @location(0) vec4<f32> {
    let glows = in.surface.z > 0.5 && in.surface.z < 1.5;
    return vec4<f32>(select(vec3<f32>(0.0), in.color.rgb * in.color.a, glows), 1.0);
}

fn blur(at: vec2<f32>, step: vec2<f32>) -> vec4<f32> {
    let size = vec2<f32>(textureDimensions(part_texture));
    var total = vec4<f32>(0.0);
    var weight = 0.0;
    for (var i = -8; i <= 8; i++) {
        let w = exp(-f32(i * i) / 26.0);
        let uv = clamp((at + step * f32(i)) / size, vec2<f32>(0.0), vec2<f32>(1.0));
        total += textureSampleLevel(part_texture, part_sampler, uv, 0.0) * w;
        weight += w;
    }
    return total / weight;
}

@fragment
fn fs_blur_across(in: FullscreenOut) -> @location(0) vec4<f32> {
    return blur(in.pos.xy, vec2<f32>(1.0, 0.0));
}

@fragment
fn fs_blur_down(in: FullscreenOut) -> @location(0) vec4<f32> {
    return blur(in.pos.xy, vec2<f32>(0.0, 1.0));
}

// Lays the glow over the picture.
@fragment
fn fs_add_glow(in: FullscreenOut) -> @location(0) vec4<f32> {
    let uv = in.ndc * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5);
    return vec4<f32>(textureSampleLevel(part_texture, part_sampler, uv, 0.0).rgb * 0.55, 0.0);
}

// ---- Background ------------------------------------------------------------

struct FullscreenOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) ndc: vec2<f32>,
};

@vertex
fn vs_fullscreen(@builtin(vertex_index) i: u32) -> FullscreenOut {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u)) * 2.0 - 1.0;
    var out: FullscreenOut;
    out.pos = vec4<f32>(p, 0.0, 1.0);
    out.ndc = p;
    return out;
}

@fragment
fn fs_background(in: FullscreenOut) -> @location(0) vec4<f32> {
    let alpha = g.background_top.w;
    if (g.acc.x > 0.5 && g.acc_more.y > 0.5 && alpha > 0.5) {
        let near = g.inv_view_proj * vec4<f32>(in.ndc, 0.0, 1.0);
        let far = g.inv_view_proj * vec4<f32>(in.ndc, 1.0, 1.0);
        let dir = normalize(far.xyz / far.w - near.xyz / near.w);
        return vec4<f32>(tone(sky(dir) + sun_disc(dir)), 1.0);
    }
    let color = mix(g.background_bottom.rgb, g.background_top.rgb, in.ndc.y * 0.5 + 0.5);
    return vec4<f32>(color * alpha, alpha);
}

// ---- OpenGL ----------------------------------------------------------------

// OpenGL can't view one texture as both Unorm and sRGB, and its copies decode sRGB
// without encoding it again. So there the finished picture passes through here,
// which reads it as linear and encodes it for the texture egui shows.
@group(0) @binding(3) var finished: texture_2d<f32>;

@fragment
fn fs_encode(in: FullscreenOut) -> @location(0) vec4<f32> {
    let c = textureLoad(finished, vec2<i32>(in.pos.xy), 0);
    let low = c.rgb * 12.92;
    let high = 1.055 * pow(c.rgb, vec3<f32>(1.0 / 2.4)) - 0.055;
    return vec4<f32>(select(high, low, c.rgb <= vec3<f32>(0.0031308)), c.a);
}

// ---- Floor grid ------------------------------------------------------------

struct GridOut {
    @location(0) color: vec4<f32>,
    @builtin(frag_depth) depth: f32,
};

fn grid_lines(p: vec2<f32>, spacing: f32, width: f32) -> f32 {
    let c = p / spacing;
    let d = fwidth(c);
    let g2 = abs(fract(c - 0.5) - 0.5) / max(d, vec2<f32>(1e-5));
    return 1.0 - min(min(g2.x, g2.y) / width, 1.0);
}

fn axis_line(v: f32, width: f32) -> f32 {
    return 1.0 - min(abs(v) / (max(fwidth(v), 1e-5) * width), 1.0);
}

@fragment
fn fs_grid(in: FullscreenOut) -> GridOut {
    let near_h = g.inv_view_proj * vec4<f32>(in.ndc, 0.0, 1.0);
    let far_h = g.inv_view_proj * vec4<f32>(in.ndc, 1.0, 1.0);
    let near = near_h.xyz / near_h.w;
    let far = far_h.xyz / far_h.w;
    let t = (g.params.x - near.y) / (far.y - near.y);
    if (t <= 0.0 || t >= 1.0) {
        discard;
    }
    let world = near + (far - near) * t;
    let clip = g.view_proj * vec4<f32>(world, 1.0);
    let p = world.xz - g.floor.xy;

    let cell = max(fwidth(p).x, fwidth(p).y);
    let minor_fade = 1.0 - smoothstep(0.12, 0.4, cell);
    let mid_fade = 1.0 - smoothstep(0.8, 3.0, cell);
    let minor = grid_lines(p, 1.0, 1.0) * 0.16 * minor_fade;
    let mid = grid_lines(p, 10.0, 1.1) * 0.24 * mid_fade;
    let major = grid_lines(p, 100.0, 1.2) * 0.34;
    var line_alpha = max(max(minor, mid), major);
    var color = g.grid_color.rgb;

    // The two center lines are the axes' colors on a dark background, as in Blender. Those
    // wash out on a light background, so there they go near black, as in Maya. A floor going by
    // has no middle, so it has none.
    let light = dot(g.background_top.rgb, vec3<f32>(0.2126, 0.7152, 0.0722)) > 0.2;
    let x_axis = axis_line(p.y, 1.4) * (1.0 - g.floor.z);
    let z_axis = axis_line(p.x, 1.4) * (1.0 - g.floor.z);
    if (x_axis > 0.01) {
        color = mix(color, select(vec3<f32>(0.62, 0.10, 0.12), vec3<f32>(0.004), light), x_axis);
        line_alpha = max(line_alpha, x_axis * 0.7);
    }
    if (z_axis > 0.01) {
        color = mix(color, select(vec3<f32>(0.10, 0.22, 0.60), vec3<f32>(0.004), light), z_axis);
        line_alpha = max(line_alpha, z_axis * 0.7);
    }

    let dist = distance(world, g.eye.xyz);
    let fade = 1.0 - smoothstep(g.params.y * 0.35, g.params.y, dist);
    line_alpha *= fade * g.background_bottom.w;

    // Shadows on the floor are a dark layer underneath the lines.
    var shadow_alpha = 0.0;
    if (g.params.z > 0.5 && g.sky.w > 0.5) {
        shadow_alpha = clamp((1.0 - sunlight(world, vec3<f32>(0.0, 1.0, 0.0))) * g.sun_color.w * 1.3, 0.0, 1.0) * fade;
    }
    let alpha = 1.0 - (1.0 - line_alpha) * (1.0 - shadow_alpha);
    if (alpha < 0.004) {
        discard;
    }
    var out: GridOut;
    out.color = vec4<f32>(color * line_alpha / alpha, alpha);
    out.depth = clip.z / clip.w;
    return out;
}

// ---- Parts and bones -------------------------------------------------------

struct VertexIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) edge: vec3<f32>,
    @location(3) m0: vec4<f32>,
    @location(4) m1: vec4<f32>,
    @location(5) m2: vec4<f32>,
    @location(6) m3: vec4<f32>,
    @location(7) color: vec4<f32>,
    @location(8) edge_color: vec4<f32>,
    @location(9) uv: vec2<f32>,
    // x: material layer or -1, y: one over the studs a picture covers, z: finish
    @location(10) surface: vec4<f32>,
    // Scale then offset for uv, for a Texture that repeats.
    @location(11) uv_xf: vec4<f32>,
};

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) edge: vec3<f32>,
    @location(3) color: vec4<f32>,
    @location(4) edge_color: vec4<f32>,
    @location(5) uv: vec2<f32>,
    // Where on the part, in studs from its middle, and which way its face points there.
    @location(6) stud: vec3<f32>,
    @location(7) local_n: vec3<f32>,
    @location(8) @interpolate(flat) surface: vec4<f32>,
    // Which ways a material picture's right and up run here, in the world.
    @location(9) tangent: vec3<f32>,
    @location(10) bitangent: vec3<f32>,
};

@vertex
fn vs_mesh(v: VertexIn) -> VertexOut {
    let world = v.m0 * v.pos.x + v.m1 * v.pos.y + v.m2 * v.pos.z + v.m3;
    // Dividing by squared scale keeps normals correct on stretched boxes.
    let sx = max(dot(v.m0.xyz, v.m0.xyz), 1e-8);
    let sy = max(dot(v.m1.xyz, v.m1.xyz), 1e-8);
    let sz = max(dot(v.m2.xyz, v.m2.xyz), 1e-8);
    let n = v.m0.xyz * (v.normal.x / sx) + v.m1.xyz * (v.normal.y / sy) + v.m2.xyz * (v.normal.z / sz);
    var out: VertexOut;
    out.pos = g.view_proj * world;
    out.world = world.xyz;
    out.normal = n;
    out.edge = v.edge;
    out.color = v.color;
    out.edge_color = v.edge_color;
    out.uv = v.uv * v.uv_xf.xy + v.uv_xf.zw;
    out.stud = v.pos * vec3<f32>(sqrt(sx), sqrt(sy), sqrt(sz));
    out.local_n = v.normal;
    out.surface = v.surface;
    // Matches the sides `material_uv` lays the picture on.
    let a = abs(v.normal);
    var right = vec3<f32>(1.0, 0.0, 0.0);
    var up = vec3<f32>(0.0, 1.0, 0.0);
    if (a.x >= a.y && a.x >= a.z) {
        right = vec3<f32>(0.0, 0.0, 1.0);
    } else if (a.y >= a.z) {
        up = vec3<f32>(0.0, 0.0, -1.0);
    }
    out.tangent = v.m0.xyz * right.x + v.m1.xyz * right.y + v.m2.xyz * right.z;
    out.bitangent = v.m0.xyz * up.x + v.m1.xyz * up.y + v.m2.xyz * up.z;
    return out;
}

// A fixed studio rig, like Blender's solid viewport: soft sky and ground fill, a
// key from above-front, and a weak kicker from the camera side.
fn studio_light(n: vec3<f32>, view: vec3<f32>, albedo: vec3<f32>) -> vec3<f32> {
    let hemi = mix(vec3<f32>(0.20), vec3<f32>(0.64), n.y * 0.5 + 0.5);
    let to_key = normalize(vec3<f32>(0.45, 0.8, -0.55));
    let key = max(dot(n, to_key), 0.0);
    let fill = max(dot(n, view), 0.0);
    let spec = pow(max(dot(n, normalize(view + to_key)), 0.0), 40.0) * 0.08;
    return albedo * (hemi + vec3<f32>(0.46) * key + vec3<f32>(0.20) * fill) + vec3<f32>(spec);
}

// Close to how Roblox lights parts: a sun with soft shadows over a generous ambient,
// with no reflections or tone mapping, so colors stay flat and readable.
fn roblox_light(n: vec3<f32>, world: vec3<f32>, albedo: vec3<f32>) -> vec3<f32> {
    let ambient = mix(g.ground.rgb, g.sky.rgb, n.y * 0.5 + 0.5);
    let facing = max(dot(n, g.sun_dir.xyz), 0.0);
    var lit = 0.0;
    if (facing > 0.0) {
        lit = sunlight(world, n);
    }
    // Shadows take away the sun, and dim the ambient by the darkness setting.
    let shade = mix(1.0 - g.sun_color.w * 0.6, 1.0, lit);
    return albedo * (ambient * shade + g.sun_color.rgb * facing * lit);
}

// Where in a material's picture this point is. The picture is laid on whichever side of
// the part's box the point faces most, in studs, so it keeps its size however the part
// is stretched, as Roblox's materials do.
fn material_uv(stud: vec3<f32>, local_n: vec3<f32>, surface: vec4<f32>) -> vec2<f32> {
    let a = abs(local_n);
    let side_x = vec2<f32>(stud.z, -stud.y);
    let side_z = vec2<f32>(stud.x, -stud.y);
    let flat_y = stud.xz;
    return select(select(side_z, flat_y, a.y >= a.z), side_x, a.x >= a.y && a.x >= a.z) * surface.y;
}

@fragment
fn fs_mesh(in: VertexOut) -> @location(0) vec4<f32> {
    let has_material = in.surface.x >= 0.0;
    let muv = material_uv(in.stud, in.local_n, in.surface);
    let layer = i32(max(in.surface.x, 0.0));
    // Sampled every time, since a texture lookup has to happen in step across neighbors.
    let mcolor = textureSample(material_colors, material_sampler, muv, layer);
    let bump = textureSample(material_normals, material_sampler, muv, layer).xyz * 2.0 - 1.0;
    let rough_map = textureSample(material_rough, material_sampler, muv, layer).r;
    let metal_map = textureSample(material_metal, material_sampler, muv, layer).r;
    var n = normalize(in.normal);
    let maps = u32(in.surface.w + 0.5);
    if ((maps & 1u) != 0u) {
        n = normalize(normalize(in.tangent) * bump.x + normalize(in.bitangent) * bump.y + n * bump.z);
    }
    let view = normalize(g.eye.xyz - in.world);
    let texel = textureSample(part_texture, part_sampler, in.uv);
    // Roblox tints a material's picture with the part's color where the picture's alpha
    // says so, and leaves the rest, such as the grout between bricks, its own color.
    let base = select(in.color.rgb, mcolor.rgb * mix(vec3<f32>(1.0), in.color.rgb, mcolor.a), has_material);
    let finish = in.surface.z;
    var albedo = mix(base, texel.rgb, texel.a);
    // Weights being painted color the mesh spot by spot.
    if (in.edge.x < -0.5) {
        albedo = -in.edge - vec3<f32>(1.0);
    }
    var alpha = in.color.a;
    if (finish > 2.5) {
        // A Decal or Texture: its picture tinted by its color, clear where the picture is.
        albedo = texel.rgb * in.color.rgb;
        alpha = texel.a * in.color.a;
    }
    var color: vec3<f32>;
    if (g.acc.x > 0.5) {
        let rough = select(fract(in.surface.z) / 0.4, rough_map, (maps & 2u) != 0u);
        let metal = select(0.0, metal_map, (maps & 4u) != 0u);
        color = tone(accustomed_light(n, view, in.world, albedo, rough, metal));
    } else if (g.params.z > 0.5) {
        color = roblox_light(n, in.world, albedo);
    } else {
        color = studio_light(n, view, albedo);
    }
    if (g.acc.x > 0.5) {
        // Its shine is in its light already. Neon goes by its own color alone.
        if (finish > 0.5 && finish < 1.5) {
            color = tone(pow(albedo, vec3<f32>(1.44)) * 7.0 + vec3<f32>(0.01));
        }
    } else if (finish > 0.5 && finish < 1.5) {
        // Neon is lit from within, so light and shadow barely touch it.
        color = mix(albedo * 1.45, color, 0.12);
    } else if (finish > 1.5 && finish < 2.5) {
        // Metals, glass and ice catch a sharp highlight from the light.
        let to_light = select(normalize(vec3<f32>(0.45, 0.8, -0.55)), g.sun_dir.xyz, g.params.z > 0.5);
        let shine = pow(max(dot(n, normalize(view + to_light)), 0.0), 48.0);
        color += vec3<f32>(shine * 0.32);
    }

    let width = fwidth(in.edge);
    let e = in.edge / max(width, vec3<f32>(1e-5));
    let edge = 1.0 - min(min(min(e.x, e.y), e.z) / 1.2, 1.0);
    color = mix(color, in.edge_color.rgb, edge * in.edge_color.a);
    // Real meshes have no box edges to outline, so selection lights their rim.
    if (in.edge.x > 1.5) {
        let rim = pow(1.0 - max(dot(n, view), 0.0), 2.5);
        color = mix(color, in.edge_color.rgb, rim * in.edge_color.a);
    }
    return vec4<f32>(color, alpha);
}

// Bones and joints: almost flat, like a UI overlay, with a dark rim so they hold
// their edge against light and dark surfaces alike.
@fragment
fn fs_overlay(in: VertexOut) -> @location(0) vec4<f32> {
    let n = normalize(in.normal);
    let ndv = max(dot(n, normalize(g.eye.xyz - in.world)), 0.0);
    let shade = mix(0.42, 1.0, smoothstep(0.0, 0.45, ndv));
    return vec4<f32>(in.color.rgb * shade, 1.0);
}

// ---- Camera effects --------------------------------------------------------

// What a camera's effects need besides the picture so far, all measured against Studio.
@group(2) @binding(0) var shot: texture_2d<f32>;
@group(2) @binding(1) var shot_soft: texture_2d<f32>;
@group(2) @binding(2) var shot_bright: texture_2d<f32>;
@group(2) @binding(3) var shot_veil: texture_2d<f32>;

// How far something this far away is blurred, in the pixels of a screen 764 high.
fn out_of_focus(away: f32) -> f32 {
    let off = max(abs(away - g.look_focus.x) - g.look_focus.y, 0.0);
    if (away < g.look_focus.x) {
        return 13.0 * (1.0 - exp(-off / 22.0)) * g.look_focus.z;
    }
    return 4.9 * pow(min(off / 38.0, 1.0), 1.3) * g.look_focus.w;
}

// Red is how far each spot is blurred, and green is where the sky shows.
@fragment
fn fs_veil(in: VertexOut) -> @location(0) vec4<f32> {
    return vec4<f32>(out_of_focus(distance(in.world, g.eye.xyz)) / 16.0, 0.0, 0.0, 1.0);
}

@fragment
fn fs_veil_sky(in: FullscreenOut) -> @location(0) vec4<f32> {
    let near = g.inv_view_proj * vec4<f32>(in.ndc, 0.0, 1.0);
    let far = g.inv_view_proj * vec4<f32>(in.ndc, 1.0, 1.0);
    let dir = normalize(far.xyz / far.w - near.xyz / near.w);
    // The floor isn't a part, so where it is comes from the way this looks.
    let down = (g.params.x - g.eye.y) / dir.y;
    let away = select(1000.0, min(down, 1000.0), down > 0.0);
    return vec4<f32>(out_of_focus(away) / 16.0, select(0.0, 1.0, dir.y > 0.0), 0.0, 1.0);
}

// The light a color stands for before Roblox fits it to the screen, and back.
fn to_light(c: vec3<f32>) -> vec3<f32> {
    if (g.look_tint.w < 0.5) {
        return c;
    }
    let y = clamp(c, vec3<f32>(0.0), vec3<f32>(0.97));
    let b = 0.03 - 0.59 * y;
    return (-b + sqrt(b * b + 4.0 * (2.51 - 2.43 * y) * 0.14 * y)) / (2.0 * (2.51 - 2.43 * y));
}

fn from_light(x: vec3<f32>) -> vec3<f32> {
    if (g.look_tint.w < 0.5) {
        return min(x, vec3<f32>(1.0));
    }
    return clamp(x * (2.51 * x + 0.03) / (x * (2.43 * x + 0.59) + 0.14), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn soft_picture(at: vec2<f32>, way: vec2<f32>, spread: f32) -> vec4<f32> {
    // The pictures blurred are a quarter of the size.
    return blur(at, way * max(spread / 4.0 * 0.28, 0.25));
}

fn shrunk(ndc: vec2<f32>) -> vec4<f32> {
    let uv = ndc * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5);
    let texel = 1.0 / vec2<f32>(textureDimensions(part_texture));
    var total = vec4<f32>(0.0);
    for (var i = 0; i < 4; i++) {
        let off = vec2<f32>(f32(i & 1) * 2.0 - 1.0, f32(i >> 1u) * 2.0 - 1.0) * texel;
        total += textureSampleLevel(part_texture, part_sampler, clamp(uv + off, texel, 1.0 - texel), 0.0) * 0.25;
    }
    return total;
}

@fragment
fn fs_shrink(in: FullscreenOut) -> @location(0) vec4<f32> {
    return shrunk(in.ndc);
}

// What Bloom spreads: whatever's brighter than its threshold.
@fragment
fn fs_bright(in: FullscreenOut) -> @location(0) vec4<f32> {
    let light = to_light(shrunk(in.ndc).rgb);
    let most = max(light.r, max(light.g, light.b));
    return vec4<f32>(light * max(most - g.look_light.y, 0.0) / max(most, 0.0001) / 4.0, 1.0);
}

@fragment
fn fs_soft_across(in: FullscreenOut) -> @location(0) vec4<f32> {
    return soft_picture(in.pos.xy, vec2<f32>(1.0, 0.0), g.look.y);
}

@fragment
fn fs_soft_down(in: FullscreenOut) -> @location(0) vec4<f32> {
    return soft_picture(in.pos.xy, vec2<f32>(0.0, 1.0), g.look.y);
}

@fragment
fn fs_bright_across(in: FullscreenOut) -> @location(0) vec4<f32> {
    return soft_picture(in.pos.xy, vec2<f32>(1.0, 0.0), g.look.z);
}

@fragment
fn fs_bright_down(in: FullscreenOut) -> @location(0) vec4<f32> {
    return soft_picture(in.pos.xy, vec2<f32>(0.0, 1.0), g.look.z);
}

fn encoded(c: vec3<f32>) -> vec3<f32> {
    return select(1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - 0.055, c * 12.92, c <= vec3<f32>(0.0031308));
}

fn decoded(c: vec3<f32>) -> vec3<f32> {
    return select(pow((c + 0.055) / 1.055, vec3<f32>(2.4)), c / 12.92, c <= vec3<f32>(0.04045));
}

// Color Grading's Retro, as a line through what Studio made of these shades.
fn retro(c: f32) -> f32 {
    var from_ = array<f32, 14>(0.0, 12.0, 20.0, 27.0, 40.0, 53.0, 68.0, 89.0, 115.0, 140.0, 157.0, 175.0, 193.0, 255.0);
    var to_ = array<f32, 14>(12.0, 29.0, 40.0, 48.0, 60.0, 70.0, 80.0, 95.0, 114.0, 135.0, 152.0, 172.0, 197.0, 255.0);
    let at = clamp(c, 0.0, 1.0) * 255.0;
    for (var i = 1; i < 14; i++) {
        if (at <= from_[i]) {
            return mix(to_[i - 1], to_[i], (at - from_[i - 1]) / (from_[i] - from_[i - 1])) / 255.0;
        }
    }
    return 1.0;
}

// The picture with everything the camera's effects do to it.
@fragment
fn fs_look(in: FullscreenOut) -> @location(0) vec4<f32> {
    let uv = in.ndc * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5);
    let size = vec2<f32>(textureDimensions(shot));
    let edge = 0.5 / size;
    let unit = g.look_sun.w;
    var color = textureSampleLevel(shot, part_sampler, uv, 0.0);

    let own = textureSampleLevel(shot_veil, part_sampler, clamp(uv, edge, 1.0 - edge), 0.0).r * 16.0 * unit;
    let evenly = min(g.look.y, 6.0 * unit);
    let widest = max(length(vec2<f32>(max(g.look_focus.z * 13.0, g.look_focus.w * 4.9) * unit * g.look_more.x, evenly)), 0.0);
    if (widest > 0.4) {
        let still = max(length(vec2<f32>(own * g.look_more.x, evenly)), 0.05);
        var weight = widest * widest * 0.2 / max(still * still, 0.01);
        var total = color * weight;
        for (var i = 1; i < 48; i++) {
            let share = f32(i) / 48.0;
            let turn = f32(i) * 2.399963;
            let away = sqrt(share) * 2.2 * widest;
            let at = clamp(uv + vec2<f32>(cos(turn), sin(turn)) * away / size, edge, 1.0 - edge);
            let theirs = textureSampleLevel(shot_veil, part_sampler, at, 0.0).r * 16.0 * unit * g.look_more.x;
            // Something sharp doesn't spill onto what's blurred next to it, nor get spilled on
            // by it unless that's in front.
            let spread = max(length(vec2<f32>(min(theirs, max(own * g.look_more.x, theirs * 0.7)), evenly)), 0.05);
            // Rings further out stand for the same area, so this is a plain bell curve.
            let w = exp(-away * away / (2.0 * spread * spread)) / max(spread * spread, 0.01);
            total += textureSampleLevel(shot, part_sampler, at, 0.0) * w * widest * widest * 0.2;
            weight += w * widest * widest * 0.2;
        }
        color = total / weight;
    }
    let far_blur = smoothstep(4.0 * unit, 7.0 * unit, g.look.y);
    if (far_blur > 0.0) {
        color = mix(color, textureSampleLevel(shot_soft, part_sampler, clamp(uv, 2.0 * edge, 1.0 - 2.0 * edge), 0.0), far_blur);
    }

    var light = vec3<f32>(0.0);
    if (g.look_light.x > 0.0) {
        light += textureSampleLevel(shot_bright, part_sampler, clamp(uv, 2.0 * edge, 1.0 - 2.0 * edge), 0.0).rgb * 4.0 * 5.0 * g.look_light.x;
    }
    if (g.look_light.z > 0.0 && g.look_sun.z > 0.5) {
        let sun = g.look_sun.xy * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5);
        // As much of the way to the sun as is open sky, the end by the sun most of all.
        var open = 0.0;
        var weight = 0.0;
        for (var i = 0; i < 32; i++) {
            let share = (f32(i) + 0.5) / 32.0;
            let at = clamp(mix(sun, uv, share), edge, 1.0 - edge);
            let w = exp(-share * 3.0);
            open += textureSampleLevel(shot_veil, part_sampler, at, 0.0).g * w;
            weight += w;
        }
        let spread = max(g.look_light.w, 0.05);
        let away = length((uv - sun) * size) / size.y;
        let reach = 0.28 * pow(spread, 0.6);
        light += vec3<f32>(g.look_light.z * 4.2 / pow(spread, 1.6) * exp(-away / reach) * open / weight);
    }
    // Where the picture is see-through, its color comes with that worked in already.
    let alpha = max(color.a, 0.0);
    let solid = select(1.0, alpha, alpha < 0.999);
    var rgb = color.rgb / max(solid, 0.0001);
    if (max(light.r, max(light.g, light.b)) > 0.0) {
        rgb = from_light(to_light(rgb) + light);
    }

    var shown = encoded(max(rgb, vec3<f32>(0.0)));
    if (g.look.w > 0.5) {
        shown = vec3<f32>(retro(shown.r), retro(shown.g), retro(shown.b));
    }
    let grey = dot(shown, vec3<f32>(0.34, 0.55, 0.11));
    shown = mix(vec3<f32>(grey), shown, 1.0 + g.look_color.z);
    shown = (shown - 0.5) * (1.0 + g.look_color.y) + 0.5 + g.look_color.x;
    shown = clamp(clamp(shown, vec3<f32>(0.0), vec3<f32>(4.0)) * g.look_tint.rgb, vec3<f32>(0.0), vec3<f32>(1.0));
    return vec4<f32>(decoded(shown) * solid, alpha);
}

// ---- Particles, Beams and Trails -------------------------------------------

struct EffectIn {
    @location(0) pos: vec3<f32>,
    @location(1) nearer: f32,
    @location(2) uv: vec2<f32>,
    @location(3) next_uv: vec2<f32>,
    @location(4) color: vec4<f32>,
    // How far on to the next picture, LightEmission, and 1 with no picture
    @location(5) mixing: vec4<f32>,
};

struct EffectOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) next_uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) mixing: vec4<f32>,
};

@vertex
fn vs_effect(v: EffectIn) -> EffectOut {
    var out: EffectOut;
    out.pos = g.view_proj * vec4<f32>(v.pos, 1.0);
    if (v.nearer != 0.0) {
        // ZOffset changes what it's in front of, and not where or how big it looks.
        let away = g.eye.xyz - v.pos;
        let far = max(length(away), 1e-4);
        let moved = g.view_proj * vec4<f32>(v.pos + away / far * min(v.nearer, far * 0.98), 1.0);
        out.pos.z = clamp(moved.z / max(moved.w, 1e-5), 0.0, 1.0) * out.pos.w;
    }
    out.uv = v.uv;
    out.next_uv = v.next_uv;
    out.color = v.color;
    out.mixing = v.mixing;
    return out;
}

// Into a layer of their own, encoded for the screen as Roblox mixes them. Its alpha is how much
// of what's behind they cover, which LightEmission takes away from.
@fragment
fn fs_effect(in: EffectOut) -> @location(0) vec4<f32> {
    let now = textureSample(part_texture, part_sampler, in.uv);
    let next = textureSample(part_texture, part_sampler, in.next_uv);
    let picture = select(mix(now, next, in.mixing.x), vec4<f32>(1.0), in.mixing.z > 0.5);
    let alpha = picture.a * in.color.a;
    return vec4<f32>(encoded(picture.rgb) * in.color.rgb * alpha, alpha * (1.0 - in.mixing.y));
}

// Roblox mixes effects in before it fits the picture to the screen, so with Accustomed on that's
// undone for what's behind them, and done again after. A plain color of an effect's comes out as
// 0.7 of the light it stands for, and a little less when it's bright, measured in Studio.
fn to_mixed(c: vec3<f32>) -> vec3<f32> {
    if (g.acc.x < 0.5) {
        return encoded(max(c, vec3<f32>(0.0)));
    }
    let y = clamp(c, vec3<f32>(0.0), vec3<f32>(0.985));
    let b = 0.03 - 0.59 * y;
    var x = (-b + sqrt(b * b + 4.0 * (2.51 - 2.43 * y) * 0.14 * y)) / (2.0 * (2.51 - 2.43 * y));
    x = select(x, (-0.859 + sqrt(0.7379 + 1.88 * x)) / 0.94, x > vec3<f32>(0.3));
    let light = min(x / max(g.acc.y, 1e-4), vec3<f32>(4.2));
    return encoded(light / (0.7 - 0.16 * light));
}

fn from_mixed(c: vec3<f32>) -> vec3<f32> {
    let color = decoded(max(c, vec3<f32>(0.0)));
    if (g.acc.x < 0.5) {
        return min(color, vec3<f32>(1.0));
    }
    return tone(0.7 * color / (1.0 + 0.16 * color));
}

// The picture so far, in `shot`, with the layer of effects, in `shot_soft`, over it.
@fragment
fn fs_over(in: FullscreenOut) -> @location(0) vec4<f32> {
    let at = vec2<i32>(in.pos.xy);
    let behind = textureLoad(shot, at, 0);
    let layer = textureLoad(shot_soft, at, 0);
    if (max(max(layer.r, layer.g), max(layer.b, layer.a)) < 0.002) {
        return behind;
    }
    if (behind.a > 0.999) {
        return vec4<f32>(from_mixed(layer.rgb + to_mixed(behind.rgb) * (1.0 - layer.a)), 1.0);
    }
    // With nothing behind it, light that would only add to that has to cover it a little to show.
    let covers = clamp(max(layer.a, max(layer.r, max(layer.g, layer.b))), 0.0, 1.0);
    let alpha = covers + behind.a * (1.0 - covers);
    let own = to_mixed(behind.rgb / max(behind.a, 1e-4)) * behind.a * (1.0 - layer.a);
    return vec4<f32>(from_mixed((layer.rgb + own) / max(alpha, 1e-4)) * alpha, alpha);
}
