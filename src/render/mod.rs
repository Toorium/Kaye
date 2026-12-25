//! Draws the 3D viewport into its own texture, which egui then shows as an image.

pub mod meshes;

use std::collections::HashMap;
use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use eframe::egui_wgpu::{self, wgpu};
use glam::{Mat4, Vec2, Vec3, Vec4};
use wgpu::util::DeviceExt;

use meshes::{MeshData, MeshKind, MeshRange, Vertex};

use crate::accustomed::Placed;
use crate::assets::TextureData;
use crate::effects::Corner;
use crate::materials::MapKind;
use crate::rbxmesh::RobloxMesh;

const COLOR_STORAGE: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const COLOR_TARGET: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const PART_TEXTURE: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
/// Normal maps hold directions, not colors, so they're read as they are.
const NORMAL_MAPS: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// Roughness and metalness pictures hold one amount.
const AMOUNT_MAPS: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;
/// Effects can be brighter than white until they're all mixed together.
const LAYER: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Globals {
    view_proj: [[f32; 4]; 4],
    inv_view_proj: [[f32; 4]; 4],
    shadow_matrix: [[f32; 4]; 4],
    eye: [f32; 4],
    params: [f32; 4],
    sun_dir: [f32; 4],
    sun_color: [f32; 4],
    sky: [f32; 4],
    ground: [f32; 4],
    background_top: [f32; 4],
    background_bottom: [f32; 4],
    grid_color: [f32; 4],
    floor: [f32; 4],
    acc: [f32; 4],
    acc_ambient: [f32; 4],
    acc_away: [f32; 4],
    acc_air: [f32; 4],
    acc_more: [f32; 4],
    acc_around: [[f32; 4]; 3],
    acc_sky: [[f32; 4]; crate::accustomed::SKY_COLORS],
    lights: [[[f32; 4]; 3]; crate::accustomed::MOST_LIGHTS],
    look: [f32; 4],
    look_color: [f32; 4],
    look_tint: [f32; 4],
    look_light: [f32; 4],
    look_focus: [f32; 4],
    look_sun: [f32; 4],
    look_more: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Instance {
    model: [[f32; 4]; 4],
    color: [f32; 4],
    edge: [f32; 4],
    /// x: material picture, or -1 for none. y: one over the studs a picture covers.
    /// z: the `Finish`, as a number, plus how rough it is times 0.4.
    /// w: which of the normal, roughness and metalness pictures have arrived, as bits.
    surface: [f32; 4],
    /// Scale, then offset, for the texture's coordinates.
    uv: [f32; 4],
}

#[derive(Clone, Copy, Debug)]
pub struct DrawItem {
    pub mesh: MeshKind,
    /// The asset id of its texture, if it has one.
    pub texture: Option<u64>,
    pub model: Mat4,
    /// Linear color; alpha below one draws it in the transparent pass.
    pub color: Vec4,
    /// Linear outline color; alpha is the outline's strength.
    pub edge: Vec4,
    pub surface: Surface,
}

/// How lighting treats a surface, besides its color and pictures.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Finish {
    #[default]
    Matte,
    Glow,
    Shiny,
    /// A Decal or Texture: its picture tinted by its color, clear where the picture is.
    Decal,
}

/// Everything about a surface past its color: a material's pictures, and how a texture repeats.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Surface {
    /// The material's slot in the picture stacks, once its color picture has arrived.
    pub material: Option<u32>,
    /// Whether its normal map has arrived too.
    pub bumps: bool,
    /// And its roughness and metalness pictures, which only Accustomed uses.
    pub rough_map: bool,
    pub metal_map: bool,
    /// Goes for the whole surface without the picture, from 0 for a mirror to 1.
    pub roughness: f32,
    pub tile_studs: f32,
    pub finish: Finish,
    pub uv_scale: [f32; 2],
    pub uv_offset: [f32; 2],
}

impl Surface {
    pub const PLAIN: Surface = Surface { material: None, bumps: false, rough_map: false, metal_map: false, roughness: 0.6, tile_studs: 1.0, finish: Finish::Matte, uv_scale: [1.0, 1.0], uv_offset: [0.0, 0.0] };

    /// A Roblox material's look, using whichever of its pictures are ready.
    /// `ready` goes by `MapKind`.
    pub fn of(material: crate::materials::Material, ready: [bool; 4]) -> Surface {
        use crate::materials::Look;
        let finish = match material.look() {
            Look::Matte => Finish::Matte,
            Look::Glow => Finish::Glow,
            Look::Shiny => Finish::Shiny,
        };
        let roughness = material.roughness();
        let [color, bumps, rough_map, metal_map] = ready.map(|map| map && ready[0]);
        let material = material.layer().filter(|_| color);
        Surface { material, bumps, rough_map, metal_map, roughness, tile_studs: crate::materials::TILE_STUDS, finish, ..Surface::PLAIN }
    }
}

/// A material picture that's arrived, for its slot in one of the stacks.
#[derive(Clone)]
pub struct MaterialMap {
    pub layer: u32,
    pub kind: MapKind,
    pub data: Arc<TextureData>,
}

/// How the scene looks this frame. Colors are linear.
#[derive(Clone, Copy, Debug)]
pub struct SceneStyle {
    pub shaded: bool,
    /// The sun's view of the scene, when shadows are on.
    pub shadow_matrix: Option<Mat4>,
    pub sun_dir: Vec3,
    pub sun_color: Vec3,
    pub sky: Vec3,
    pub ground: Vec3,
    pub shadow_softness: f32,
    pub shadow_strength: f32,
    pub floor_shadows: bool,
    pub shadow_lift: f32,
    pub background_top: Vec3,
    pub background_bottom: Vec3,
    pub background_alpha: f32,
    pub grid_color: Vec3,
    pub grid_opacity: f32,
    pub accustomed: Option<Accustomed>,
}

/// What Accustomed needs besides the sun and shadows it shares with Shaded.
#[derive(Clone, Copy, Debug)]
pub struct Accustomed {
    pub exposure: f32,
    pub environment_diffuse: f32,
    pub environment_specular: f32,
    pub ambient: Vec3,
    pub away: Vec3,
    pub daylight: crate::accustomed::Daylight,
    pub air: Vec4,
    pub sky: bool,
    pub glow: bool,
}

/// A mesh bent to this frame's pose. Its vertices are already in the world.
pub struct SkinnedMesh {
    pub asset: u64,
    pub vertices: Vec<Vertex>,
}

pub struct FrameInput {
    /// Size in physical pixels.
    pub size: [u32; 2],
    pub view_proj: Mat4,
    pub eye: Vec3,
    pub grid_y: f32,
    pub grid_fade: f32,
    /// How far the grid has moved along X and Z, when the floor goes by under a walk.
    pub floor_gone: Option<Vec2>,
    pub parts: Vec<DrawItem>,
    /// Drawn after the parts, in the order given.
    pub bones: Vec<DrawItem>,
    /// Every downloaded mesh and texture this frame uses.
    pub meshes: Vec<(u64, Arc<RobloxMesh>)>,
    pub textures: Vec<(u64, Arc<TextureData>)>,
    /// Every material picture that has arrived. Only ones not sent before are uploaded.
    pub material_maps: Vec<MaterialMap>,
    pub skinned: Vec<SkinnedMesh>,
    /// Particles, Beams and Trails, the furthest first, each with the texture it's drawn with.
    pub effects: Vec<(Option<u64>, Vec<crate::effects::Corner>)>,
    /// The lights in parts, for Accustomed.
    pub lights: Vec<Placed>,
    /// Draw bones over the parts instead of letting parts hide them.
    pub bones_on_top: bool,
    pub style: SceneStyle,
    /// What the camera looked through does to the picture.
    pub look: crate::camera_effects::Look,
}

struct Target {
    size: [u32; 2],
    resolved_view: wgpu::TextureView,
    /// Absent without antialiasing, when drawing goes straight to `resolved_view`.
    msaa_view: Option<wgpu::TextureView>,
    depth_view: wgpu::TextureView,
    /// The last step on OpenGL, which can't see one texture as both formats.
    encode: Option<EncodeStep>,
    /// Made the first time a camera's effects show in it.
    effects: Option<EffectTarget>,
    /// Made the first time something in it glows.
    glow: Option<GlowTarget>,
    /// Made the first time there are particles, Beams or Trails in it.
    layer: Option<LayerTarget>,
    /// The finished picture egui shows, which `read_pixels` copies out.
    shown: wgpu::Texture,
}

/// Where particles, Beams and Trails are drawn by themselves, to be mixed into the picture
/// before them as Roblox does it.
struct LayerTarget {
    behind: wgpu::TextureView,
    layer: wgpu::TextureView,
    /// Absent without antialiasing, as the picture's own is.
    msaa: Option<wgpu::TextureView>,
    /// The picture and the layer, for the step that puts them together.
    both: wgpu::BindGroup,
}

impl LayerTarget {
    fn new(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, size: [u32; 2], samples: u32) -> Self {
        let make = |label: &str, format: wgpu::TextureFormat, samples: u32| {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: samples,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: if samples > 1 { wgpu::TextureUsages::RENDER_ATTACHMENT } else { wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING },
                view_formats: &[],
            });
            texture.create_view(&Default::default())
        };
        let (behind, layer) = (make("kaye behind effects", COLOR_TARGET, 1), make("kaye effects layer", LAYER, 1));
        // The last two slots are the camera effects' own.
        let entries: Vec<wgpu::BindGroupEntry> = [&behind, &layer, &layer, &layer].into_iter().enumerate().map(|(i, view)| wgpu::BindGroupEntry { binding: i as u32, resource: wgpu::BindingResource::TextureView(view) }).collect();
        let both = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("kaye effects over"), layout, entries: &entries });
        Self { msaa: (samples > 1).then(|| make("kaye effects msaa", LAYER, samples)), both, behind, layer }
    }
}

/// Small pictures that Neon's glow is drawn in and blurred back and forth between.
struct GlowTarget {
    views: [wgpu::TextureView; 2],
    groups: [wgpu::BindGroup; 2],
    depth: wgpu::TextureView,
}

impl GlowTarget {
    fn new(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, sampler: &wgpu::Sampler, size: [u32; 2]) -> Self {
        let make = |label: &str, format: wgpu::TextureFormat| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: (size[0] / 4).max(1), height: (size[1] / 4).max(1), depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
        };
        let textures = [make("kaye glow", COLOR_TARGET), make("kaye glow blurred", COLOR_TARGET)];
        Self {
            views: textures.each_ref().map(|t| t.create_view(&Default::default())),
            groups: textures.each_ref().map(|t| create_texture_group(device, layout, sampler, t)),
            depth: make("kaye glow depth", DEPTH).create_view(&Default::default()),
        }
    }
}

/// What a camera's effects are worked out in: the picture before them, small blurred pictures,
/// and how blurred each spot is.
struct EffectTarget {
    shot: wgpu::TextureView,
    shot_group: wgpu::BindGroup,
    soft: [wgpu::TextureView; 2],
    soft_groups: [wgpu::BindGroup; 2],
    bright: [wgpu::TextureView; 2],
    bright_groups: [wgpu::BindGroup; 2],
    veil: wgpu::TextureView,
    veil_depth: wgpu::TextureView,
    /// Everything the last step reads.
    all: wgpu::BindGroup,
}

impl EffectTarget {
    fn new(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, all_layout: &wgpu::BindGroupLayout, sampler: &wgpu::Sampler, size: [u32; 2]) -> Self {
        let make = |label: &str, format: wgpu::TextureFormat, less: u32| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: (size[0] / less).max(1), height: (size[1] / less).max(1), depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
        };
        let view = |texture: &wgpu::Texture| texture.create_view(&Default::default());
        let group = |texture: &wgpu::Texture| create_texture_group(device, layout, sampler, texture);
        let shot = make("kaye shot", COLOR_TARGET, 1);
        let soft = [make("kaye soft", COLOR_TARGET, 4), make("kaye soft across", COLOR_TARGET, 4)];
        let bright = [make("kaye bright", COLOR_TARGET, 4), make("kaye bright across", COLOR_TARGET, 4)];
        let veil = make("kaye veil", COLOR_TARGET, 2);
        let read = [&shot, &soft[0], &bright[0], &veil].map(view);
        let entries: Vec<wgpu::BindGroupEntry> = read.iter().enumerate().map(|(i, view)| wgpu::BindGroupEntry { binding: i as u32, resource: wgpu::BindingResource::TextureView(view) }).collect();
        let all = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("kaye effects"), layout: all_layout, entries: &entries });
        Self {
            shot_group: group(&shot),
            soft_groups: soft.each_ref().map(group),
            bright_groups: bright.each_ref().map(group),
            soft: soft.each_ref().map(view),
            bright: bright.each_ref().map(view),
            veil: view(&veil),
            veil_depth: view(&make("kaye veil depth", DEPTH, 2)),
            shot: view(&shot),
            all,
        }
    }
}

/// Draws the finished picture into the texture egui shows, encoding it on the way.
struct EncodeStep {
    shown: wgpu::TextureView,
    source: wgpu::BindGroup,
}

/// Only built on OpenGL.
struct EncodePipeline {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
}

impl EncodePipeline {
    fn new(device: &wgpu::Device, shader: &wgpu::ShaderModule) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("kaye encode layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("kaye encode pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("kaye encode"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some("vs_fullscreen"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some("fs_encode"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: COLOR_STORAGE,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        Self { layout, pipeline }
    }
}

struct Pipelines {
    background: wgpu::RenderPipeline,
    grid: wgpu::RenderPipeline,
    opaque: wgpu::RenderPipeline,
    transparent: wgpu::RenderPipeline,
    overlay: wgpu::RenderPipeline,
    decal: wgpu::RenderPipeline,
    glow: wgpu::RenderPipeline,
    blur_across: wgpu::RenderPipeline,
    blur_down: wgpu::RenderPipeline,
    add_glow: wgpu::RenderPipeline,
    veil: wgpu::RenderPipeline,
    veil_sky: wgpu::RenderPipeline,
    shrink: wgpu::RenderPipeline,
    bright: wgpu::RenderPipeline,
    soft_across: wgpu::RenderPipeline,
    soft_down: wgpu::RenderPipeline,
    bright_across: wgpu::RenderPipeline,
    bright_down: wgpu::RenderPipeline,
    look: wgpu::RenderPipeline,
    effect: wgpu::RenderPipeline,
    over: wgpu::RenderPipeline,
    /// `over` into the picture a camera's effects start from.
    over_aside: wgpu::RenderPipeline,
}

/// A picture on its way back from the graphics card.
pub struct Reading {
    buffer: wgpu::Buffer,
    size: [u32; 2],
    ready: std::sync::mpsc::Receiver<Result<(), wgpu::BufferAsyncError>>,
}

impl Reading {
    /// The picture, waiting for it if it isn't here yet.
    pub fn finish(self, rs: &egui_wgpu::RenderState) -> Option<image::RgbaImage> {
        let _ = rs.device.poll(wgpu::PollType::Poll);
        let came = self.ready.try_recv().ok();
        let came = match came {
            Some(came) => came,
            None => {
                rs.device.poll(wgpu::PollType::wait_indefinitely()).ok()?;
                self.ready.recv().ok()?
            }
        };
        came.ok()?;
        let Reading { buffer, size: [width, height], .. } = self;
        let row = width * 4;
        let padded = row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let slice = buffer.slice(..);
        let mut pixels = Vec::with_capacity((row * height) as usize);
        {
            let mapped = slice.get_mapped_range().ok()?;
            for line in mapped.chunks(padded as usize).take(height as usize) {
                pixels.extend_from_slice(&line[..row as usize]);
            }
        }
        buffer.unmap();
        image::RgbaImage::from_raw(width, height, pixels)
    }
}

pub struct ViewportRenderer {
    shader: wgpu::ShaderModule,
    globals: wgpu::Buffer,
    layout: wgpu::BindGroupLayout,
    pipeline_layout: wgpu::PipelineLayout,
    effects_layout: wgpu::BindGroupLayout,
    effects_pipeline_layout: wgpu::PipelineLayout,
    bind_group: wgpu::BindGroup,
    shadow_globals: wgpu::BindGroup,
    shadow_sampler: wgpu::Sampler,
    material_maps: MaterialMaps,
    shadow_pipeline: wgpu::RenderPipeline,
    shadow_view: wgpu::TextureView,
    shadow_size: u32,
    samples: u32,
    pipelines: Pipelines,
    encode_pipeline: Option<EncodePipeline>,
    /// Every mesh there is, also kept here so a new one can rebuild the buffers below.
    mesh_data: MeshData,
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    ranges: HashMap<MeshKind, MeshRange>,
    instances: wgpu::Buffer,
    instance_capacity: usize,
    /// What `instances` holds, so a frame only sends what changed. Sitting still or
    /// orbiting, a big model's parts stay put, and resending them all was most of a frame.
    sent: Vec<Instance>,
    /// Last frame's list, kept to be filled again. A fresh one this size every frame costs
    /// more than filling it.
    spare: Vec<Instance>,
    /// Refilled every frame with the vertices of skinned meshes.
    skin_vertices: wgpu::Buffer,
    skin_capacity: usize,
    /// Refilled every frame with the pieces of particles, Beams and Trails, four corners each.
    corners: wgpu::Buffer,
    /// Two triangles for every piece `corners` has room for.
    corner_order: wgpu::Buffer,
    corner_room: usize,
    texture_layout: wgpu::BindGroupLayout,
    texture_sampler: wgpu::Sampler,
    /// One clear pixel, for everything with no texture of its own.
    no_texture: wgpu::BindGroup,
    textures: HashMap<u64, wgpu::BindGroup>,
    target: Option<Target>,
    texture_id: Option<egui::TextureId>,
    /// Its picture is only read back, so egui isn't given it. Egui would keep it for good.
    pub off_screen: bool,
}

fn create_shadow_map(device: &wgpu::Device, size: u32) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("kaye shadow map"),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

/// Every material's color and normal pictures, each set stacked in one texture so a frame
/// binds them once. Slots fill in as Roblox's pictures arrive. Until then a part shows its
/// plain color, since the shader is told which slots are ready.
struct MaterialMaps {
    /// By `MapKind`.
    stacks: [wgpu::Texture; 4],
    views: [wgpu::TextureView; 4],
    sampler: wgpu::Sampler,
    /// Slots already filled.
    filled: std::collections::HashSet<(u32, MapKind)>,
}

fn create_stack(device: &wgpu::Device, label: &str, size: u32, format: wgpu::TextureFormat) -> wgpu::Texture {
    let layers = crate::materials::textured().len().max(1) as u32;
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width: size, height: size, depth_or_array_layers: layers },
        mip_level_count: size.ilog2() + 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

impl MaterialMaps {
    fn new(device: &wgpu::Device) -> Self {
        let stacks = MapKind::ALL.map(|kind| {
            let format = match kind {
                MapKind::Color => PART_TEXTURE,
                MapKind::Normal => NORMAL_MAPS,
                MapKind::Roughness | MapKind::Metalness => AMOUNT_MAPS,
            };
            create_stack(device, "kaye material pictures", kind.size(), format)
        });
        let array = wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() };
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("kaye material sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: 4,
            ..Default::default()
        });
        Self { views: stacks.each_ref().map(|s| s.create_view(&array)), stacks, sampler, filled: Default::default() }
    }

    /// Fills any slot whose picture has just arrived.
    fn fill(&mut self, queue: &wgpu::Queue, maps: &[MaterialMap]) {
        for map in maps {
            let slot = (map.layer, map.kind);
            let texture = &self.stacks[map.kind as usize];
            let size = texture.width();
            // Every slot is the same size, so a picture that isn't can't go in.
            if self.filled.contains(&slot) || map.data.width != size || map.data.height != size || map.layer >= texture.depth_or_array_layers() {
                continue;
            }
            let mut side = size;
            for (level, pixels) in map.data.levels.iter().enumerate().take(texture.mip_level_count() as usize) {
                // The pictures of one amount are grey, so one of their channels says it all.
                let grey: Vec<u8>;
                let (pixels, each) = if texture.format() == AMOUNT_MAPS {
                    grey = pixels.iter().step_by(4).copied().collect();
                    (&grey, 1)
                } else {
                    (pixels, 4)
                };
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo { texture, mip_level: level as u32, origin: wgpu::Origin3d { x: 0, y: 0, z: map.layer }, aspect: wgpu::TextureAspect::All },
                    pixels,
                    wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(side * each), rows_per_image: Some(side) },
                    wgpu::Extent3d { width: side, height: side, depth_or_array_layers: 1 },
                );
                side = (side / 2).max(1);
            }
            self.filled.insert(slot);
        }
    }
}

fn create_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    globals: &wgpu::Buffer,
    shadow_view: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
    materials: &MaterialMaps,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("kaye globals"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: globals.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(shadow_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(&materials.views[0]),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::TextureView(&materials.views[1]),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: wgpu::BindingResource::Sampler(&materials.sampler),
            },
            wgpu::BindGroupEntry {
                binding: 7,
                resource: wgpu::BindingResource::TextureView(&materials.views[2]),
            },
            wgpu::BindGroupEntry {
                binding: 8,
                resource: wgpu::BindingResource::TextureView(&materials.views[3]),
            },
        ],
    })
}

const VERTEX_ATTRS: [wgpu::VertexAttribute; 4] = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x3, 9 => Float32x2];
const INSTANCE_ATTRS: [wgpu::VertexAttribute; 8] = wgpu::vertex_attr_array![
    3 => Float32x4, 4 => Float32x4, 5 => Float32x4, 6 => Float32x4,
    7 => Float32x4, 8 => Float32x4, 10 => Float32x4, 11 => Float32x4
];

fn vertex_layouts() -> [Option<wgpu::VertexBufferLayout<'static>>; 2] {
    [
        Some(wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Vertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &VERTEX_ATTRS,
        }),
        Some(wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Instance>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &INSTANCE_ATTRS,
        }),
    ]
}

fn create_pipelines(device: &wgpu::Device, shader: &wgpu::ShaderModule, layouts: [&wgpu::PipelineLayout; 2], samples: u32) -> Pipelines {
    let [layout, effects_layout] = layouts;
    let multisample = wgpu::MultisampleState {
        count: samples,
        mask: !0,
        alpha_to_coverage_enabled: false,
    };
    let depth = |write: bool, compare: wgpu::CompareFunction| wgpu::DepthStencilState {
        format: DEPTH,
        depth_write_enabled: Some(write),
        depth_compare: Some(compare),
        stencil: Default::default(),
        bias: Default::default(),
    };
    let color_target = |blend: Option<wgpu::BlendState>| {
        [Some(wgpu::ColorTargetState {
            format: COLOR_TARGET,
            blend,
            write_mask: wgpu::ColorWrites::ALL,
        })]
    };
    let single = wgpu::MultisampleState::default();
    let fullscreen = |label: &str, fragment: &str, depth_state: Option<wgpu::DepthStencilState>, multisample: wgpu::MultisampleState, blend: Option<wgpu::BlendState>| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(if matches!(fragment, "fs_look" | "fs_over") { effects_layout } else { layout }),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some("vs_fullscreen"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: depth_state,
            multisample,
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some(fragment),
                compilation_options: Default::default(),
                targets: &color_target(blend),
            }),
            multiview_mask: None,
            cache: None,
        })
    };
    let buffers = vertex_layouts();
    let mesh = |label: &str, fragment: &str, depth_state: wgpu::DepthStencilState, multisample: wgpu::MultisampleState, blend: Option<wgpu::BlendState>| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some("vs_mesh"),
                compilation_options: Default::default(),
                buffers: &buffers,
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: Some(wgpu::Face::Back),
                ..Default::default()
            },
            depth_stencil: Some(depth_state),
            multisample,
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some(fragment),
                compilation_options: Default::default(),
                targets: &color_target(blend),
            }),
            multiview_mask: None,
            cache: None,
        })
    };
    Pipelines {
        background: fullscreen("kaye background", "fs_background", Some(depth(false, wgpu::CompareFunction::Always)), multisample, None),
        grid: fullscreen(
            "kaye grid",
            "fs_grid",
            Some(depth(false, wgpu::CompareFunction::LessEqual)),
            multisample,
            Some(wgpu::BlendState::ALPHA_BLENDING),
        ),
        opaque: mesh("kaye opaque", "fs_mesh", depth(true, wgpu::CompareFunction::Less), multisample, None),
        transparent: mesh(
            "kaye transparent",
            "fs_mesh",
            depth(false, wgpu::CompareFunction::Less),
            multisample,
            Some(wgpu::BlendState::ALPHA_BLENDING),
        ),
        overlay: mesh("kaye overlay", "fs_overlay", depth(true, wgpu::CompareFunction::LessEqual), multisample, None),
        // Pulled toward the camera, so a decal never flickers through the face it's on,
        // even a baseplate's face running a thousand studs away.
        decal: mesh(
            "kaye decal",
            "fs_mesh",
            wgpu::DepthStencilState {
                bias: wgpu::DepthBiasState { constant: -64, slope_scale: -2.0, clamp: 0.0 },
                ..depth(false, wgpu::CompareFunction::LessEqual)
            },
            multisample,
            Some(wgpu::BlendState::ALPHA_BLENDING),
        ),
        glow: mesh("kaye glow", "fs_glow", depth(true, wgpu::CompareFunction::Less), single, None),
        blur_across: fullscreen("kaye blur across", "fs_blur_across", None, single, None),
        blur_down: fullscreen("kaye blur down", "fs_blur_down", None, single, None),
        veil: mesh("kaye veil", "fs_veil", depth(true, wgpu::CompareFunction::Less), single, None),
        veil_sky: fullscreen("kaye veil sky", "fs_veil_sky", Some(depth(false, wgpu::CompareFunction::Always)), single, None),
        shrink: fullscreen("kaye shrink", "fs_shrink", None, single, None),
        bright: fullscreen("kaye bright", "fs_bright", None, single, None),
        soft_across: fullscreen("kaye soft across", "fs_soft_across", None, single, None),
        soft_down: fullscreen("kaye soft down", "fs_soft_down", None, single, None),
        bright_across: fullscreen("kaye bright across", "fs_bright_across", None, single, None),
        bright_down: fullscreen("kaye bright down", "fs_bright_down", None, single, None),
        look: fullscreen("kaye look", "fs_look", Some(depth(false, wgpu::CompareFunction::Always)), multisample, None),
        effect: device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("kaye effect"),
            layout: Some(layout),
            vertex: wgpu::VertexState {
                module: shader,
                entry_point: Some("vs_effect"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Corner>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32, 2 => Float32x2, 3 => Float32x2, 4 => Float32x4, 5 => Float32x4],
                })],
            },
            primitive: Default::default(),
            depth_stencil: Some(depth(false, wgpu::CompareFunction::LessEqual)),
            multisample,
            fragment: Some(wgpu::FragmentState {
                module: shader,
                entry_point: Some("fs_effect"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState { format: LAYER, blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING), write_mask: wgpu::ColorWrites::ALL })],
            }),
            multiview_mask: None,
            cache: None,
        }),
        over: fullscreen("kaye effects over", "fs_over", Some(depth(false, wgpu::CompareFunction::Always)), multisample, None),
        over_aside: fullscreen("kaye effects over aside", "fs_over", None, single, None),
        add_glow: fullscreen(
            "kaye add glow",
            "fs_add_glow",
            Some(depth(false, wgpu::CompareFunction::Always)),
            multisample,
            Some(wgpu::BlendState {
                color: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add },
                alpha: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add },
            }),
        ),
    }
}

impl ViewportRenderer {
    pub fn new(device: &wgpu::Device, antialiasing: bool, shadow_size: u32) -> Self {
        let shader = device.create_shader_module(wgpu::include_wgsl!("shader.wgsl"));
        let samples = if antialiasing { 4 } else { 1 };
        let shadow_size = shadow_size.max(1);

        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("kaye globals"),
            size: std::mem::size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let uniform_entry = wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("kaye globals layout"),
            entries: &[
                uniform_entry,
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 7,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 8,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("kaye part texture layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let texture_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("kaye part sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("kaye pipeline layout"),
            bind_group_layouts: &[Some(&layout), Some(&texture_layout)],
            immediate_size: 0,
        });

        let effects_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("kaye effects layout"),
            entries: &std::array::from_fn::<_, 4, _>(|i| wgpu::BindGroupLayoutEntry {
                binding: i as u32,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }),
        });
        let effects_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("kaye effects pipeline layout"),
            bind_group_layouts: &[Some(&layout), Some(&texture_layout), Some(&effects_layout)],
            immediate_size: 0,
        });

        // The shadow pass writes the map, so it can't also have the map bound.
        let shadow_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("kaye shadow layout"),
            entries: &[uniform_entry],
        });
        let shadow_globals = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("kaye shadow globals"),
            layout: &shadow_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: globals.as_entire_binding(),
            }],
        });
        let shadow_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("kaye shadow pipeline layout"),
            bind_group_layouts: &[Some(&shadow_layout)],
            immediate_size: 0,
        });
        let shadow_buffers = vertex_layouts();
        let shadow_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("kaye shadow"),
            layout: Some(&shadow_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_shadow"),
                compilation_options: Default::default(),
                buffers: &shadow_buffers,
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: Some(wgpu::Face::Back),
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: wgpu::DepthBiasState {
                    constant: 2,
                    slope_scale: 2.0,
                    clamp: 0.0,
                },
            }),
            multisample: Default::default(),
            fragment: None,
            multiview_mask: None,
            cache: None,
        });
        let shadow_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("kaye shadow sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });
        let shadow_view = create_shadow_map(device, shadow_size);
        let material_maps = MaterialMaps::new(device);
        let bind_group = create_bind_group(device, &layout, &globals, &shadow_view, &shadow_sampler, &material_maps);
        let pipelines = create_pipelines(device, &shader, [&pipeline_layout, &effects_pipeline_layout], samples);

        let (mesh, ranges) = meshes::build_all();
        let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("kaye vertices"),
            contents: bytemuck::cast_slice(&mesh.vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("kaye indices"),
            contents: bytemuck::cast_slice(&mesh.indices),
            usage: wgpu::BufferUsages::INDEX,
        });

        let instance_capacity = 256;
        let no_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("kaye no texture"),
            size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: PART_TEXTURE,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let no_texture = create_texture_group(device, &texture_layout, &texture_sampler, &no_texture);
        Self {
            shader,
            globals,
            layout,
            pipeline_layout,
            effects_layout,
            effects_pipeline_layout,
            bind_group,
            shadow_globals,
            shadow_sampler,
            material_maps,
            shadow_pipeline,
            shadow_view,
            shadow_size,
            samples,
            pipelines,
            encode_pipeline: None,
            mesh_data: mesh,
            vertices,
            indices,
            ranges: ranges.into_iter().collect(),
            instances: create_instance_buffer(device, instance_capacity),
            instance_capacity,
            sent: Vec::new(),
            spare: Vec::new(),
            skin_vertices: create_skin_buffer(device, 1024),
            skin_capacity: 1024,
            corners: create_corner_buffers(device, 1024).0,
            corner_order: create_corner_buffers(device, 1024).1,
            corner_room: 1024,
            texture_layout,
            texture_sampler,
            no_texture,
            textures: HashMap::new(),
            target: None,
            texture_id: None,
            off_screen: false,
        }
    }

    /// Applies quality settings, rebuilding only what they affect.
    pub fn configure(&mut self, device: &wgpu::Device, antialiasing: bool, shadow_size: u32) {
        let samples = if antialiasing { 4 } else { 1 };
        if samples != self.samples {
            self.samples = samples;
            self.pipelines = create_pipelines(device, &self.shader, [&self.pipeline_layout, &self.effects_pipeline_layout], samples);
            self.target = None;
        }
        let shadow_size = shadow_size.max(1);
        if shadow_size != self.shadow_size {
            self.shadow_size = shadow_size;
            self.shadow_view = create_shadow_map(device, shadow_size);
            self.bind_group = create_bind_group(device, &self.layout, &self.globals, &self.shadow_view, &self.shadow_sampler, &self.material_maps);
        }
    }

    fn ensure_target(&mut self, rs: &egui_wgpu::RenderState, size: [u32; 2]) {
        if self.target.as_ref().is_some_and(|t| t.size == size) {
            return;
        }
        let device = &rs.device;
        let extent = wgpu::Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: 1,
        };
        let color = |label: &'static str, format: wgpu::TextureFormat, usage: wgpu::TextureUsages, view_formats: &'static [wgpu::TextureFormat]| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: extent,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats,
            })
        };
        // Stored as plain Unorm because that is what egui samples, but rendered
        // through an sRGB view so blending and MSAA resolve happen in linear.
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let shown_usage = usage | wgpu::TextureUsages::COPY_SRC;
        let (resolved_view, sample_view, encode, shown_texture) = if rs.adapter.get_downlevel_capabilities().flags.contains(wgpu::DownlevelFlags::VIEW_FORMATS) {
            let resolved = color("kaye viewport", COLOR_STORAGE, shown_usage, &[COLOR_TARGET]);
            let view = resolved.create_view(&wgpu::TextureViewDescriptor {
                format: Some(COLOR_TARGET),
                ..Default::default()
            });
            (view, resolved.create_view(&Default::default()), None, resolved)
        } else {
            let drawn = color("kaye viewport", COLOR_TARGET, usage, &[]).create_view(&Default::default());
            let shown_texture = color("kaye viewport shown", COLOR_STORAGE, shown_usage, &[]);
            let shown = shown_texture.create_view(&Default::default());
            let pipeline = self.encode_pipeline.get_or_insert_with(|| EncodePipeline::new(device, &self.shader));
            let source = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("kaye encode source"),
                layout: &pipeline.layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&drawn),
                }],
            });
            (drawn, shown.clone(), Some(EncodeStep { shown, source }), shown_texture)
        };
        let samples = self.samples;
        let attachment = |label: &str, format: wgpu::TextureFormat| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: extent,
                    mip_level_count: 1,
                    sample_count: samples,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        let msaa_view = (samples > 1).then(|| attachment("kaye viewport msaa", COLOR_TARGET));
        let depth_view = attachment("kaye viewport depth", DEPTH);

        let mut renderer = rs.renderer.write();
        match self.texture_id {
            Some(id) => renderer.update_egui_texture_from_wgpu_texture(device, &sample_view, wgpu::FilterMode::Linear, id),
            None if self.off_screen => {}
            None => {
                self.texture_id = Some(renderer.register_native_texture(device, &sample_view, wgpu::FilterMode::Linear));
            }
        }
        self.target = Some(Target {
            size,
            resolved_view,
            msaa_view,
            depth_view,
            encode,
            effects: None,
            glow: None,
            layer: None,
            shown: shown_texture,
        });
    }

    /// Copies the last picture drawn back from the graphics card, waiting for it. The
    /// colors are as they're shown, already encoded for the screen.
    pub fn read_pixels(&self, rs: &egui_wgpu::RenderState) -> Option<image::RgbaImage> {
        self.start_reading(rs)?.finish(rs)
    }

    /// Sets the last picture drawn on its way back, so another can be drawn meanwhile.
    pub fn start_reading(&self, rs: &egui_wgpu::RenderState) -> Option<Reading> {
        let target = self.target.as_ref()?;
        let [width, height] = target.size;
        let row = width * 4;
        let padded = row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let buffer = rs.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("kaye picture"),
            size: u64::from(padded) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = rs.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("kaye picture") });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &target.shown,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        rs.queue.submit([encoder.finish()]);
        let (tx, ready) = std::sync::mpsc::channel();
        buffer.slice(..).map_async(wgpu::MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
        Some(Reading { buffer, size: target.size, ready })
    }

    /// Sends anything new to the graphics card. Meshes join the shared buffers, which
    /// are rebuilt on the rare frame one arrives.
    fn upload_assets(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, input: &FrameInput) {
        let mut added = false;
        for (id, mesh) in &input.meshes {
            let kind = MeshKind::Asset(*id);
            if self.ranges.contains_key(&kind) {
                continue;
            }
            let range = MeshRange {
                first_index: self.mesh_data.indices.len() as u32,
                index_count: mesh.indices.len() as u32,
                base_vertex: self.mesh_data.vertices.len() as i32,
            };
            self.mesh_data.vertices.extend(mesh.vertices());
            self.mesh_data.indices.extend_from_slice(&mesh.indices);
            self.ranges.insert(kind, range);
            added = true;
        }
        if added {
            self.vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("kaye vertices"),
                contents: bytemuck::cast_slice(&self.mesh_data.vertices),
                usage: wgpu::BufferUsages::VERTEX,
            });
            self.indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("kaye indices"),
                contents: bytemuck::cast_slice(&self.mesh_data.indices),
                usage: wgpu::BufferUsages::INDEX,
            });
        }
        for (id, texture) in &input.textures {
            if !self.textures.contains_key(id) {
                let group = upload_texture(device, queue, &self.texture_layout, &self.texture_sampler, texture);
                self.textures.insert(*id, group);
            }
        }
    }

    /// Fills the buffer of corners, and works out where each batch landed in it.
    fn upload_corners(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, input: &FrameInput) -> Vec<std::ops::Range<u32>> {
        let total: usize = input.effects.iter().map(|e| e.1.len()).sum();
        if total > self.corner_room {
            self.corner_room = total.next_power_of_two();
            (self.corners, self.corner_order) = create_corner_buffers(device, self.corner_room);
        }
        let mut start = 0;
        let mut ranges = Vec::with_capacity(input.effects.len());
        for (_, corners) in &input.effects {
            queue.write_buffer(&self.corners, (start * std::mem::size_of::<Corner>()) as u64, bytemuck::cast_slice(corners));
            let end = start + corners.len();
            ranges.push((start / 4 * 6) as u32..(end / 4 * 6) as u32);
            start = end;
        }
        ranges
    }

    /// Fills the skinned vertex buffer, and works out where each mesh landed in it.
    fn upload_skinned(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, input: &FrameInput) -> Vec<MeshRange> {
        let total: usize = input.skinned.iter().map(|s| s.vertices.len()).sum();
        if total > self.skin_capacity {
            self.skin_capacity = total.next_power_of_two();
            self.skin_vertices = create_skin_buffer(device, self.skin_capacity);
        }
        let mut offset = 0;
        let mut ranges = Vec::with_capacity(input.skinned.len());
        for skinned in &input.skinned {
            queue.write_buffer(&self.skin_vertices, (offset * std::mem::size_of::<Vertex>()) as u64, bytemuck::cast_slice(&skinned.vertices));
            let shape = self.ranges.get(&MeshKind::Asset(skinned.asset)).copied().unwrap_or_default();
            ranges.push(MeshRange { base_vertex: offset as i32, ..shape });
            offset += skinned.vertices.len();
        }
        ranges
    }

    pub fn render(&mut self, rs: &egui_wgpu::RenderState, input: &FrameInput) -> egui::TextureId {
        let size = [input.size[0].max(1), input.size[1].max(1)];
        self.ensure_target(rs, size);
        let (device, queue) = (&rs.device, &rs.queue);
        self.upload_assets(device, queue, input);
        self.material_maps.fill(queue, &input.material_maps);
        let skin_ranges = self.upload_skinned(device, queue, input);
        let corner_ranges = self.upload_corners(device, queue, input);
        let style = &input.style;
        let has_shadows = style.shaded && style.shadow_matrix.is_some();

        let look = &input.look;
        let has_look = !look.is_plain();
        // Blur and Bloom sizes against how far they spread, and focus, measured in Studio with
        // a picture this high.
        let unit = size[1] as f32 / 764.0;
        let spread = |amount: f32| amount * (0.44 - 0.0017 * amount);
        let sun = input.view_proj * style.sun_dir.extend(0.0);

        queue.write_buffer(
            &self.globals,
            0,
            bytemuck::bytes_of(&Globals {
                view_proj: input.view_proj.to_cols_array_2d(),
                inv_view_proj: input.view_proj.inverse().to_cols_array_2d(),
                shadow_matrix: style.shadow_matrix.unwrap_or(Mat4::IDENTITY).to_cols_array_2d(),
                eye: input.eye.extend(1.0).into(),
                params: [
                    input.grid_y,
                    input.grid_fade,
                    if style.shaded { 1.0 } else { 0.0 },
                    if has_shadows { 1.0 } else { 0.0 },
                ],
                sun_dir: style.sun_dir.extend(style.shadow_softness).into(),
                sun_color: style.sun_color.extend(style.shadow_strength).into(),
                sky: style.sky.extend(if style.floor_shadows { 1.0 } else { 0.0 }).into(),
                ground: style.ground.extend(style.shadow_lift).into(),
                background_top: style.background_top.extend(style.background_alpha).into(),
                background_bottom: style.background_bottom.extend(style.grid_opacity).into(),
                grid_color: style.grid_color.extend(1.0 / self.shadow_size as f32).into(),
                floor: input.floor_gone.map_or([0.0; 4], |gone| [gone.x, gone.y, 1.0, 0.0]),
                acc: style.accustomed.map_or([0.0; 4], |a| [1.0, a.exposure, a.environment_diffuse, a.environment_specular]),
                acc_ambient: style.accustomed.map_or([0.0; 4], |a| a.ambient.extend(0.0).into()),
                acc_away: style.accustomed.map_or([0.0; 4], |a| a.away.extend(0.0).into()),
                acc_air: style.accustomed.map_or([0.0; 4], |a| a.air.into()),
                acc_more: style.accustomed.map_or([0.0; 4], |a| [input.lights.len().min(crate::accustomed::MOST_LIGHTS) as f32, if a.sky { 1.0 } else { 0.0 }, 0.0, 0.0]),
                acc_around: style.accustomed.map_or([[0.0; 4]; 3], |a| a.daylight.around.map(|c| c.extend(0.0).into())),
                acc_sky: style.accustomed.map_or([[0.0; 4]; crate::accustomed::SKY_COLORS], |a| a.daylight.sky.map(|c| c.extend(0.0).into())),
                look: [if has_look { 1.0 } else { 0.0 }, spread(look.blur) * unit, look.bloom.map_or(0.0, |b| spread(b.y) * unit), if look.retro { 1.0 } else { 0.0 }],
                look_color: [look.brightness, look.contrast, look.saturation, 0.0],
                look_tint: look.tint.extend(if style.accustomed.is_some() { 1.0 } else { 0.0 }).into(),
                look_light: {
                    let ([bloom, threshold], [rays, wide]) = (look.bloom.map_or([0.0; 2], |b| [b.x, b.z]), look.rays.unwrap_or([0.0; 2]));
                    [bloom, threshold, rays, wide]
                },
                look_focus: look.focus.unwrap_or([0.0; 4]),
                look_sun: [sun.x / sun.w.abs().max(1e-6), sun.y / sun.w.abs().max(1e-6), if sun.w > 0.0 { 1.0 } else { 0.0 }, unit],
                look_more: [if look.focus.is_some() { 1.0 } else { 0.0 }, 0.0, 0.0, 0.0],
                lights: std::array::from_fn(|i| input.lights.get(i).map_or([[0.0; 4]; 3], |l| [l.pos.extend(l.range).into(), l.color.extend(l.spread).into(), l.dir.extend(l.cone).into()])),
            }),
        );

        // Highlighted parts go first in their group. Roblox rigs often have exactly
        // overlapping faces, and first drawn wins, which keeps outlines unbroken.
        // Decals go straight after the solid parts they sit on, before anything see-through.
        let (decals, parts): (Vec<&DrawItem>, Vec<&DrawItem>) = input.parts.iter().partition(|p| p.surface.finish == Finish::Decal);
        let (mut opaque, mut see_through): (Vec<&DrawItem>, Vec<&DrawItem>) = parts.into_iter().partition(|p| p.color.w >= 0.999);
        opaque.sort_by_key(|p| (p.mesh, p.texture, p.edge.w < 0.5));
        // Transparent parts have to go back to front to blend correctly.
        let depth_of = |p: &DrawItem| p.model.w_axis.truncate().distance_squared(input.eye);
        see_through.sort_by(|a, b| depth_of(b).total_cmp(&depth_of(a)));

        let mut data = std::mem::take(&mut self.spare);
        data.clear();
        data.reserve(input.parts.len() + input.bones.len());
        let push = |data: &mut Vec<Instance>, p: &DrawItem| {
            let s = p.surface;
            let finish = match s.finish {
                Finish::Matte => 0.0,
                Finish::Glow => 1.0,
                Finish::Shiny => 2.0,
                Finish::Decal => 3.0,
            };
            let maps = u8::from(s.bumps) | u8::from(s.rough_map) << 1 | u8::from(s.metal_map) << 2;
            data.push(Instance {
                model: p.model.to_cols_array_2d(),
                color: p.color.into(),
                edge: p.edge.into(),
                surface: [s.material.map_or(-1.0, |m| m as f32), 1.0 / s.tile_studs.max(0.01), finish + s.roughness.clamp(0.0, 1.0) * 0.4, maps as f32],
                uv: [s.uv_scale[0], s.uv_scale[1], s.uv_offset[0], s.uv_offset[1]],
            });
        };
        opaque.iter().for_each(|p| push(&mut data, p));
        decals.iter().for_each(|p| push(&mut data, p));
        see_through.iter().for_each(|p| push(&mut data, p));
        input.bones.iter().for_each(|p| push(&mut data, p));

        if data.len() > self.instance_capacity {
            self.instance_capacity = data.len().next_power_of_two();
            self.instances = create_instance_buffer(device, self.instance_capacity);
            self.sent.clear();
        }
        // Only the stretch that differs from what the buffer already holds is sent. Comparing
        // the whole list first is one quick pass, and settles a frame where nothing moved.
        let same =|(a, b): (&Instance, &Instance)| bytemuck::bytes_of(a) == bytemuck::bytes_of(b);
        let (first, end) = if bytemuck::cast_slice::<Instance, u8>(&data) == bytemuck::cast_slice::<Instance, u8>(&self.sent) {
            (0, 0)
        } else {
            let first = data.iter().zip(&self.sent).position(|pair| !same(pair)).unwrap_or(data.len().min(self.sent.len()));
            let end = if data.len() == self.sent.len() { data.iter().zip(&self.sent).rposition(|pair| !same(pair)).map_or(first, |last| last + 1) } else { data.len() };
            (first, end)
        };
        if first < end {
            let offset = (first * std::mem::size_of::<Instance>()) as u64;
            queue.write_buffer(&self.instances, offset, bytemuck::cast_slice(&data[first..end]));
        }
        self.spare = std::mem::replace(&mut self.sent, data);

        let ranges = &self.ranges;
        let (static_vertices, skin_vertices) = (&self.vertices, &self.skin_vertices);
        let range_of = |mesh: MeshKind| match mesh {
            MeshKind::Skinned(i) => skin_ranges[i],
            other => ranges.get(&other).copied().unwrap_or_default(),
        };
        let (textures, no_texture) = (&self.textures, &self.no_texture);
        let draw_runs = |pass: &mut wgpu::RenderPass<'_>, items: &[&DrawItem], offset: usize, textured: bool| {
            let mut start = 0;
            while start < items.len() {
                let (mesh, texture) = (items[start].mesh, items[start].texture);
                let count = items[start..].iter().take_while(|p| p.mesh == mesh && (!textured || p.texture == texture)).count();
                let r = range_of(mesh);
                let skinned = matches!(mesh, MeshKind::Skinned(_));
                if textured {
                    pass.set_bind_group(1, texture.and_then(|t| textures.get(&t)).unwrap_or(no_texture), &[]);
                }
                if skinned {
                    pass.set_vertex_buffer(0, skin_vertices.slice(..));
                }
                pass.draw_indexed(
                    r.first_index..r.first_index + r.index_count,
                    r.base_vertex,
                    (offset + start) as u32..(offset + start + count) as u32,
                );
                if skinned {
                    pass.set_vertex_buffer(0, static_vertices.slice(..));
                }
                start += count;
            }
        };

        let mut encoder = device.create_command_encoder(&Default::default());
        if has_shadows {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("kaye shadow"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.shadow_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.shadow_pipeline);
            pass.set_bind_group(0, &self.shadow_globals, &[]);
            pass.set_vertex_buffer(0, self.vertices.slice(..));
            pass.set_vertex_buffer(1, self.instances.slice(..));
            pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
            draw_runs(&mut pass, &opaque, 0, false);
        }

        let glows = style.accustomed.is_some_and(|a| a.glow) && input.parts.iter().any(|p| p.surface.finish == Finish::Glow);
        let target = self.target.as_mut().unwrap();
        if glows {
            let glow = target.glow.get_or_insert_with(|| GlowTarget::new(device, &self.texture_layout, &self.texture_sampler, size));
            {
                let mut pass = begin_small_pass(&mut encoder, &glow.views[0], Some(&glow.depth));
                pass.set_bind_group(0, &self.bind_group, &[]);
                pass.set_bind_group(1, &self.no_texture, &[]);
                pass.set_vertex_buffer(0, self.vertices.slice(..));
                pass.set_vertex_buffer(1, self.instances.slice(..));
                pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
                pass.set_pipeline(&self.pipelines.glow);
                draw_runs(&mut pass, &opaque, 0, false);
            }
            for (pipeline, from, to) in [(&self.pipelines.blur_across, 0, 1), (&self.pipelines.blur_down, 1, 0)] {
                let mut pass = begin_small_pass(&mut encoder, &glow.views[to], None);
                pass.set_bind_group(0, &self.bind_group, &[]);
                pass.set_bind_group(1, &glow.groups[from], &[]);
                pass.set_pipeline(pipeline);
                pass.draw(0..3, 0..1);
            }
        }
        if has_look {
            let effects = target.effects.get_or_insert_with(|| EffectTarget::new(device, &self.texture_layout, &self.effects_layout, &self.texture_sampler, size));
            if look.focus.is_some() || look.rays.is_some() {
                let mut pass = begin_small_pass(&mut encoder, &effects.veil, Some(&effects.veil_depth));
                pass.set_bind_group(0, &self.bind_group, &[]);
                pass.set_bind_group(1, &self.no_texture, &[]);
                pass.set_pipeline(&self.pipelines.veil_sky);
                pass.draw(0..3, 0..1);
                pass.set_vertex_buffer(0, self.vertices.slice(..));
                pass.set_vertex_buffer(1, self.instances.slice(..));
                pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
                pass.set_pipeline(&self.pipelines.veil);
                draw_runs(&mut pass, &opaque, 0, false);
            }
        }
        if !input.effects.is_empty() {
            target.layer.get_or_insert_with(|| LayerTarget::new(device, &self.effects_layout, size, self.samples));
        }
        let target = &*target;
        let effects = target.effects.as_ref().filter(|_| has_look);
        let layer = target.layer.as_ref().filter(|_| !input.effects.is_empty());
        {
            let mut pass = begin_pass(&mut encoder, target, true, wgpu::LoadOp::Clear(1.0), layer.map(|l| &l.behind).or(effects.map(|e| &e.shot)), false);
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.set_bind_group(1, &self.no_texture, &[]);
            pass.set_pipeline(&self.pipelines.background);
            pass.draw(0..3, 0..1);

            pass.set_vertex_buffer(0, self.vertices.slice(..));
            pass.set_vertex_buffer(1, self.instances.slice(..));
            pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);

            pass.set_pipeline(&self.pipelines.opaque);
            draw_runs(&mut pass, &opaque, 0, true);

            // Decals keep their own order, since each is drawn over what's already there.
            pass.set_pipeline(&self.pipelines.decal);
            for (i, item) in decals.iter().enumerate() {
                draw_runs(&mut pass, &[*item], opaque.len() + i, true);
            }

            pass.set_bind_group(1, &self.no_texture, &[]);
            pass.set_pipeline(&self.pipelines.grid);
            pass.draw(0..3, 0..1);

            pass.set_pipeline(&self.pipelines.transparent);
            // Back to front, so runs can't be formed. Each one goes alone.
            for (i, item) in see_through.iter().enumerate() {
                draw_runs(&mut pass, &[*item], opaque.len() + decals.len() + i, true);
            }
            if let Some(glow) = target.glow.as_ref().filter(|_| glows) {
                pass.set_bind_group(1, &glow.groups[0], &[]);
                pass.set_pipeline(&self.pipelines.add_glow);
                pass.draw(0..3, 0..1);
            }
        }
        if let Some(layer) = layer {
            {
                let (view, resolve_target) = layer.msaa.as_ref().map_or((&layer.layer, None), |msaa| (msaa, Some(&layer.layer)));
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("kaye effects"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view,
                        depth_slice: None,
                        resolve_target,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &target.depth_view,
                        depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_bind_group(0, &self.bind_group, &[]);
                pass.set_pipeline(&self.pipelines.effect);
                pass.set_vertex_buffer(0, self.corners.slice(..));
                pass.set_index_buffer(self.corner_order.slice(..), wgpu::IndexFormat::Uint32);
                for ((texture, _), range) in input.effects.iter().zip(corner_ranges) {
                    pass.set_bind_group(1, texture.and_then(|t| textures.get(&t)).unwrap_or(no_texture), &[]);
                    pass.draw_indexed(range, 0, 0..1);
                }
            }
            if let Some(effects) = effects {
                let mut pass = begin_small_pass(&mut encoder, &effects.shot, None);
                pass.set_bind_group(0, &self.bind_group, &[]);
                pass.set_bind_group(1, &self.no_texture, &[]);
                pass.set_bind_group(2, &layer.both, &[]);
                pass.set_pipeline(&self.pipelines.over_aside);
                pass.draw(0..3, 0..1);
            }
        }
        if let Some(effects) = effects {
            let p = &self.pipelines;
            let mut steps: Vec<(&wgpu::RenderPipeline, &wgpu::BindGroup, &wgpu::TextureView)> = Vec::new();
            if look.blur > 0.0 {
                steps.extend([(&p.shrink, &effects.shot_group, &effects.soft[0]), (&p.soft_across, &effects.soft_groups[0], &effects.soft[1]), (&p.soft_down, &effects.soft_groups[1], &effects.soft[0])]);
            }
            if look.bloom.is_some_and(|b| b.x > 0.0) {
                steps.extend([(&p.bright, &effects.shot_group, &effects.bright[0]), (&p.bright_across, &effects.bright_groups[0], &effects.bright[1]), (&p.bright_down, &effects.bright_groups[1], &effects.bright[0])]);
            }
            for (pipeline, from, to) in steps {
                let mut pass = begin_small_pass(&mut encoder, to, None);
                pass.set_bind_group(0, &self.bind_group, &[]);
                pass.set_bind_group(1, from, &[]);
                pass.set_pipeline(pipeline);
                pass.draw(0..3, 0..1);
            }
        }
        {
            // Clearing depth here is what puts bones on top of the parts.
            let depth_load = if input.bones_on_top {
                wgpu::LoadOp::Clear(1.0)
            } else {
                wgpu::LoadOp::Load
            };
            let mut pass = begin_pass(&mut encoder, target, false, depth_load, None, true);
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.set_bind_group(1, &self.no_texture, &[]);
            if let Some(effects) = effects {
                pass.set_bind_group(2, &effects.all, &[]);
                pass.set_pipeline(&self.pipelines.look);
                pass.draw(0..3, 0..1);
            } else if let Some(layer) = layer {
                pass.set_bind_group(2, &layer.both, &[]);
                pass.set_pipeline(&self.pipelines.over);
                pass.draw(0..3, 0..1);
            }
            pass.set_vertex_buffer(0, self.vertices.slice(..));
            pass.set_vertex_buffer(1, self.instances.slice(..));
            pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.set_pipeline(&self.pipelines.overlay);
            let bones: Vec<&DrawItem> = input.bones.iter().collect();
            draw_runs(&mut pass, &bones, opaque.len() + decals.len() + see_through.len(), false);
        }
        if let (Some(step), Some(encode)) = (&target.encode, &self.encode_pipeline) {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("kaye encode"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &step.shown,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&encode.pipeline);
            pass.set_bind_group(0, &step.source, &[]);
            pass.draw(0..3, 0..1);
        }
        queue.submit([encoder.finish()]);
        self.texture_id.unwrap_or_default()
    }
}

fn begin_pass<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    target: &'a Target,
    clear_color: bool,
    depth_load: wgpu::LoadOp<f32>,
    // Where the picture goes to be worked on, in place of what's shown.
    aside: Option<&'a wgpu::TextureView>,
    resolve: bool,
) -> wgpu::RenderPass<'a> {
    let (view, resolve_target) = match &target.msaa_view {
        Some(msaa) => (msaa, aside.or(resolve.then_some(&target.resolved_view))),
        None => (aside.unwrap_or(&target.resolved_view), None),
    };
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("kaye viewport"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target,
            ops: wgpu::Operations {
                load: if clear_color {
                    wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
                } else {
                    wgpu::LoadOp::Load
                },
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: &target.depth_view,
            depth_ops: Some(wgpu::Operations {
                load: depth_load,
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

/// One of the steps of the glow, over all of a small picture.
fn begin_small_pass<'a>(encoder: &'a mut wgpu::CommandEncoder, view: &'a wgpu::TextureView, depth: Option<&'a wgpu::TextureView>) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("kaye glow"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
        })],
        depth_stencil_attachment: depth.map(|view| wgpu::RenderPassDepthStencilAttachment {
            view,
            depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Discard }),
            stencil_ops: None,
        }),
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

fn create_texture_group(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, sampler: &wgpu::Sampler, texture: &wgpu::Texture) -> wgpu::BindGroup {
    let view = texture.create_view(&Default::default());
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("kaye part texture"),
        layout,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(sampler) },
        ],
    })
}

fn upload_texture(device: &wgpu::Device, queue: &wgpu::Queue, layout: &wgpu::BindGroupLayout, sampler: &wgpu::Sampler, data: &TextureData) -> wgpu::BindGroup {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("kaye part texture"),
        size: wgpu::Extent3d { width: data.width, height: data.height, depth_or_array_layers: 1 },
        mip_level_count: data.levels.len() as u32,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: PART_TEXTURE,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let (mut width, mut height) = (data.width, data.height);
    for (level, pixels) in data.levels.iter().enumerate() {
        queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &texture, mip_level: level as u32, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            pixels,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(width * 4), rows_per_image: Some(height) },
            wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        );
        (width, height) = ((width / 2).max(1), (height / 2).max(1));
    }
    create_texture_group(device, layout, sampler, &texture)
}

/// Room for this many corners, and the two triangles each four of them make.
fn create_corner_buffers(device: &wgpu::Device, room: usize) -> (wgpu::Buffer, wgpu::Buffer) {
    let corners = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("kaye effect corners"),
        size: (room * std::mem::size_of::<Corner>()) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let order: Vec<u32> = (0..room as u32 / 4).flat_map(|i| [0, 1, 2, 0, 2, 3].map(|c| i * 4 + c)).collect();
    let order = device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("kaye effect order"), contents: bytemuck::cast_slice(&order), usage: wgpu::BufferUsages::INDEX });
    (corners, order)
}

fn create_skin_buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("kaye skinned vertices"),
        size: (capacity * std::mem::size_of::<Vertex>()) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn create_instance_buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("kaye instances"),
        size: (capacity * std::mem::size_of::<Instance>()) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// Converts an sRGB color channel to linear for the shaders.
pub fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

pub fn linear_color(rgb: [f32; 3], alpha: f32) -> Vec4 {
    Vec4::new(
        srgb_to_linear(rgb[0]),
        srgb_to_linear(rgb[1]),
        srgb_to_linear(rgb[2]),
        alpha,
    )
}

pub fn linear_rgb(rgb: [u8; 3]) -> Vec3 {
    Vec3::new(
        srgb_to_linear(rgb[0] as f32 / 255.0),
        srgb_to_linear(rgb[1] as f32 / 255.0),
        srgb_to_linear(rgb[2] as f32 / 255.0),
    )
}
