//! End-to-end GPU path, headless: `.wecl` sections uploaded as-is → compute LOD cut + frustum
//! (`cluster_select.wgsl`) → one `drawIndirect` (`cluster_draw.wgsl`) → PNG. For each distance it also
//! renders the full-detail source (all level-0 clusters) with the same shader and reports how many
//! pixels differ, i.e. what the 1-pixel error threshold actually costs on screen.
//!
//! Foliage (`.wecl` v2): impostor clusters sample the atlas with a hashed alpha test
//! (`cluster_draw_foliage.wgsl`). Per distance it reports triangles, the alpha-coverage error
//! (`covered_cut / covered_full − 1`) and the silhouette XOR (pixels covered in exactly one image,
//! relative to the covered pixels of the full-detail image).
//!
//! ```text
//! cargo run -p we-cluster --release --example render_cut -- [--kind rock|terrain|tree] [--tris N]
//!     [--wecl file.wecl] [--out dir] [--threshold 1] [--size 1024] [--no-foliage] [--foliage-error S]
//!     [--distances 1.5,2,4,...] [--dir 0.35,0.55,1] [--save-all]
//! ```
#![allow(clippy::chunks_exact_to_as_chunks)]

use std::path::PathBuf;
use wgpu::util::DeviceExt;
use we_cluster::format::{CLUSTER_BYTES, WeclFile};
use we_cluster::mesh::{add, cross, dot, normalize_or, scale, sub};
use we_cluster::procgen::{Kind, generate};
use we_cluster::impostor::read_png;
use we_cluster::{BuildOptions, View, build_wecl, cut};

const SELECT_WGSL: &str = include_str!("../shaders/cluster_select.wgsl");
const DRAW_WGSL: &str = include_str!("../shaders/cluster_draw_foliage.wgsl");

type Mat4 = [[f32; 4]; 4]; // column-major

fn mat_mul(a: &Mat4, b: &Mat4) -> Mat4 {
    let mut r = [[0.0; 4]; 4];
    for c in 0..4 {
        for row in 0..4 {
            r[c][row] = (0..4).map(|k| a[k][row] * b[c][k]).sum();
        }
    }
    r
}

fn look_at(eye: [f32; 3], target: [f32; 3]) -> Mat4 {
    let f = normalize_or(sub(target, eye), [0.0, 0.0, -1.0]);
    let r = normalize_or(cross(f, [0.0, 1.0, 0.0]), [1.0, 0.0, 0.0]);
    let u = cross(r, f);
    [
        [r[0], u[0], -f[0], 0.0],
        [r[1], u[1], -f[1], 0.0],
        [r[2], u[2], -f[2], 0.0],
        [-dot(r, eye), -dot(u, eye), dot(f, eye), 1.0],
    ]
}

/// Right-handed perspective, reversed-Z (near = 1, infinity = 0), infinite far plane.
fn perspective(fovy: f32, aspect: f32, znear: f32) -> Mat4 {
    let s = 1.0 / (fovy * 0.5).tan();
    [[s / aspect, 0.0, 0.0, 0.0], [0.0, s, 0.0, 0.0], [0.0, 0.0, 0.0, -1.0], [0.0, 0.0, znear, 0.0]]
}

fn arg<T: std::str::FromStr>(name: &str, default: T) -> T {
    let a: Vec<String> = std::env::args().collect();
    a.iter().position(|x| x == name).and_then(|i| a.get(i + 1)).and_then(|v| v.parse().ok()).unwrap_or(default)
}

fn storage(binding: u32, read_only: bool, vis: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: vis,
        ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only }, has_dynamic_offset: false, min_binding_size: None },
        count: None,
    }
}

fn uniform(binding: u32, vis: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: vis,
        ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
        count: None,
    }
}

fn flag(name: &str) -> bool {
    std::env::args().any(|x| x == name)
}

/// Box-filtered mip chain of an RGBA8 image (alpha averaged: with a hashed alpha test the expected
/// coverage of every mip equals the baked coverage).
fn mips(w: u32, h: u32, rgba: &[u8]) -> Vec<(u32, u32, Vec<u8>)> {
    let mut out = vec![(w, h, rgba.to_vec())];
    while out.last().unwrap().0 > 1 || out.last().unwrap().1 > 1 {
        let (pw, ph, prev) = out.last().unwrap();
        let (nw, nh) = ((pw / 2).max(1), (ph / 2).max(1));
        let mut next = vec![0u8; (nw * nh * 4) as usize];
        for y in 0..nh {
            for x in 0..nw {
                for c in 0..4 {
                    let mut acc = 0u32;
                    for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                        let (sx, sy) = ((x * 2 + dx).min(pw - 1), (y * 2 + dy).min(ph - 1));
                        acc += prev[((sy * pw + sx) * 4 + c) as usize] as u32;
                    }
                    next[((y * nw + x) * 4 + c) as usize] = ((acc + 2) / 4) as u8;
                }
            }
        }
        out.push((nw, nh, next));
    }
    out
}

fn words_to_bytes(w: &[u32]) -> Vec<u8> {
    w.iter().flat_map(|x| x.to_le_bytes()).collect()
}

fn main() {
    let kind = Kind::parse(&arg("--kind", "rock".to_string())).expect("--kind rock|terrain|tree");
    let tris: usize = arg("--tris", 1_000_000);
    let size: u32 = arg("--size", 1024);
    let threshold: f32 = arg("--threshold", 1.0);
    let out = PathBuf::from(arg("--out", "target/render_cut".to_string()));
    std::fs::create_dir_all(&out).unwrap();
    let wecl: String = arg("--wecl", String::new());
    // Atlas images: (albedo, normal) as (w, h, rgba).
    type Img = (u32, u32, Vec<u8>);
    let mut atlas: Option<(Img, Img)> = None;
    let bytes = if wecl.is_empty() {
        let mut mesh = generate(kind, tris, 1);
        let mut opts = BuildOptions::default();
        opts.foliage.enabled = !flag("--no-foliage");
        opts.foliage.error_scale = arg("--foliage-error", opts.foliage.error_scale);
        opts.foliage.max_card_radius = arg("--max-card-radius", opts.foliage.max_card_radius);
        opts.foliage.impostor_error_scale = arg("--impostor-error", opts.foliage.impostor_error_scale);
        opts.card.enabled = false; // this renderer knows the crown impostor only
        opts.foliage.impostor = !flag("--no-impostor");
        opts.foliage.impostor_grid = arg("--impostor-grid", opts.foliage.impostor_grid);
        opts.foliage.impostor_tile = arg("--impostor-tile", opts.foliage.impostor_tile);
        opts.foliage.keep_ratio = arg("--keep", opts.foliage.keep_ratio);
        if flag("--no-recentre") {
            opts.foliage.recentre = false;
        }
        if flag("--random-thinning") {
            opts.foliage.stratified = false;
        }
        let t = std::time::Instant::now();
        let (bytes, dag) = build_wecl(&mut mesh, &opts).unwrap();
        eprintln!("built in {:.1} s", t.elapsed().as_secs_f64());
        if let Some(b) = &dag.impostor {
            we_cluster::impostor::write_atlas_png(&out, b).unwrap();
            atlas = Some(((b.width(), b.height(), b.albedo.clone()), (b.width(), b.height(), b.normal_depth.clone())));
        }
        bytes
    } else {
        std::fs::read(&wecl).unwrap()
    };
    let f = WeclFile::parse(&bytes).unwrap();
    if let (None, Some(info)) = (&atlas, &f.impostor) {
        let dir = std::path::Path::new(&wecl).parent().unwrap_or(std::path::Path::new("."));
        atlas = Some(if info.albedo_name.ends_with(".png") {
            (read_png(&dir.join(&info.albedo_name)).unwrap(), read_png(&dir.join(&info.normal_name)).unwrap())
        } else {
            // .wetex atlases (decision 0026): re-bake the pixels from the file
            let b = we_cluster::impostor::rebake(&f, info.layout.tile).unwrap();
            ((b.width(), b.height(), b.albedo.clone()), (b.width(), b.height(), b.normal_depth))
        });
    }
    let h = &f.header;
    let n = h.cluster_count;

    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapter = futures_lite::future::block_on(instance.request_adapter(&Default::default())).expect("no GPU adapter");
    let (device, queue) = futures_lite::future::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: None,
        required_limits: wgpu::Limits { max_storage_buffer_binding_size: 1 << 30, max_buffer_size: 1 << 30, ..wgpu::Limits::downlevel_defaults() },
        ..Default::default()
    }))
    .expect("device");
    eprintln!("adapter {}", adapter.get_info().name);

    let section = |off: u32, len: usize| &bytes[off as usize..off as usize + len];
    let init = |label: &str, data: &[u8], usage: wgpu::BufferUsages| {
        // Storage bindings must be non-empty and 4-byte multiples.
        let mut d = data.to_vec();
        d.resize(d.len().max(4).div_ceil(4) * 4, 0);
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some(label), contents: &d, usage })
    };
    let st = wgpu::BufferUsages::STORAGE;
    let clusters_buf = init("clusters", section(h.clusters_offset, n as usize * CLUSTER_BYTES), st);
    let vertices_buf = init("vertices", section(h.vertices_offset, h.vertex_count as usize * 12), st);
    let indices_buf = init("indices", section(h.indices_offset, h.index_bytes as usize), st);
    let visible_buf = device.create_buffer(&wgpu::BufferDescriptor { label: Some("visible"), size: n as u64 * 4, usage: st | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
    let args_buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("args"),
        size: 16,
        usage: st | wgpu::BufferUsages::INDIRECT | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let view_buf = device.create_buffer(&wgpu::BufferDescriptor { label: Some("view"), size: 144, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
    let mesh_buf = device.create_buffer(&wgpu::BufferDescriptor { label: Some("mesh"), size: 160, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });

    // Compute: select.
    let cs = wgpu::ShaderStages::COMPUTE;
    let sel_module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl(SELECT_WGSL.into()) });
    let sel_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &[storage(0, true, cs), uniform(1, cs), storage(2, false, cs), storage(3, false, cs)],
    });
    let sel_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&sel_bgl)], immediate_size: 0 });
    let cpipe = |e: &str| {
        device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some(e),
            layout: Some(&sel_layout),
            module: &sel_module,
            entry_point: Some(e),
            compilation_options: Default::default(),
            cache: None,
        })
    };
    let (reset_p, select_p) = (cpipe("reset_args"), cpipe("select_clusters"));
    let sel_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &sel_bgl,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: clusters_buf.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: view_buf.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 2, resource: visible_buf.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 3, resource: args_buf.as_entire_binding() },
        ],
    });

    // Render: draw.
    let vf = wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT;
    let vs = wgpu::ShaderStages::VERTEX;
    let draw_module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl(DRAW_WGSL.into()) });
    let fs = wgpu::ShaderStages::FRAGMENT;
    let tex_entry = |binding| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: fs,
        ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
        count: None,
    };
    let draw_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &[
            storage(0, true, vf),
            storage(1, true, vs),
            storage(2, true, vs),
            storage(3, true, vs),
            uniform(4, vf),
            tex_entry(5),
            tex_entry(6),
            wgpu::BindGroupLayoutEntry { binding: 7, visibility: fs, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
        ],
    });
    let make_atlas = |img: &Img| {
        let chain = mips(img.0, img.1, &img.2);
        let t = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("atlas"),
            size: wgpu::Extent3d { width: img.0, height: img.1, depth_or_array_layers: 1 },
            mip_level_count: chain.len() as u32,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        for (level, (w, h, px)) in chain.iter().enumerate() {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo { texture: &t, mip_level: level as u32, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
                px,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: None },
                wgpu::Extent3d { width: *w, height: *h, depth_or_array_layers: 1 },
            );
        }
        t.create_view(&Default::default())
    };
    let blank: Img = (1, 1, vec![255, 255, 255, 255]);
    let (alb_view, nrm_view) = match &atlas {
        Some((a, nrm)) => (make_atlas(a), make_atlas(nrm)),
        None => (make_atlas(&blank), make_atlas(&blank)),
    };
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Linear,
        ..Default::default()
    });
    let draw_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&draw_bgl)], immediate_size: 0 });
    let color_format = wgpu::TextureFormat::Rgba8Unorm;
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("cluster_draw"),
        layout: Some(&draw_layout),
        vertex: wgpu::VertexState { module: &draw_module, entry_point: Some("vs_main"), compilation_options: Default::default(), buffers: &[] },
        fragment: Some(wgpu::FragmentState { module: &draw_module, entry_point: Some("fs_main"), compilation_options: Default::default(), targets: &[Some(color_format.into())] }),
        primitive: wgpu::PrimitiveState { cull_mode: None, ..Default::default() },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Greater), // reversed-Z with infinite far
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    });
    let draw_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &draw_bgl,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: clusters_buf.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: visible_buf.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 2, resource: vertices_buf.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 3, resource: indices_buf.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 4, resource: mesh_buf.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(&alb_view) },
            wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::TextureView(&nrm_view) },
            wgpu::BindGroupEntry { binding: 7, resource: wgpu::BindingResource::Sampler(&sampler) },
        ],
    });
    let tex = |format, usage| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        })
    };
    let color = tex(color_format, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC);
    let depth = tex(wgpu::TextureFormat::Depth32Float, wgpu::TextureUsages::RENDER_ATTACHMENT);
    let color_view = color.create_view(&Default::default());
    let depth_view = depth.create_view(&Default::default());
    let readback = device.create_buffer(&wgpu::BufferDescriptor { label: None, size: size as u64 * size as u64 * 4 + 16, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });

    let level0: Vec<u32> = (0..n).filter(|&i| f.clusters[i as usize].level == 0).collect();
    // Distances in radii of the *source* geometry (level-0 clusters), so that runs with and without
    // the foliage branch (whose grown cards / impostor quads enlarge `h.bounds`) use the same cameras.
    let b = {
        let pts: Vec<[f32; 3]> = f
            .clusters
            .iter()
            .filter(|c| c.level == 0)
            .flat_map(|c| (0..c.vertex_count as usize).map(move |k| c.vertex_offset as usize + k))
            .map(|v| f.vertex(v).position)
            .collect();
        let (lo, hi) = we_cluster::mesh::aabb(&pts);
        let c = scale(add(lo, hi), 0.5);
        let r = pts.iter().map(|p| we_cluster::mesh::length(sub(*p, c))).fold(0.0f32, f32::max);
        [c[0], c[1], c[2], r]
    };
    let center = [b[0], b[1], b[2]];
    let dv: Vec<f32> = arg("--dir", "0.35,0.55,1".to_string()).split(',').map(|v| v.parse().unwrap()).collect();
    let dir = normalize_or([dv[0], dv[1], dv[2]], [0.0, 0.0, 1.0]);
    let fovy = 60f32.to_radians();
    let znear = 0.05f32;

    // Renders one frame; `full` = draw all level-0 clusters (CPU-written args) instead of the GPU cut.
    let render = |eye: [f32; 3], full: bool, tint: bool| -> (Vec<u8>, u32) {
        let view = View { znear, ..View::new(eye, fovy, size as f32) }.with_frustum(center, 1.0, 1e9);
        let mut vw: Vec<u32> = Vec::new();
        vw.extend(view.eye.map(f32::to_bits));
        vw.push(view.proj_scale.to_bits());
        vw.push((size as f32).to_bits());
        vw.push(znear.to_bits());
        vw.push(threshold.to_bits());
        vw.push(n);
        for p in view.frustum.unwrap() {
            vw.extend(p.map(f32::to_bits));
        }
        vw.extend([0, 1, h.max_cluster_triangles, 0]);
        queue.write_buffer(&view_buf, 0, &words_to_bytes(&vw));
        let proj = perspective(fovy, 1.0, znear);
        let clip = mat_mul(&proj, &look_at(eye, center));
        let mut mw: Vec<f32> = clip.iter().flatten().copied().collect();
        mw.extend([h.pos_origin[0], h.pos_origin[1], h.pos_origin[2], if tint { 1.0 } else { 0.0 }]);
        mw.extend([h.pos_step[0], h.pos_step[1], h.pos_step[2], 0.0]);
        mw.extend([h.uv_origin[0], h.uv_origin[1], h.uv_step[0], h.uv_step[1]]);
        mw.extend([eye[0], eye[1], eye[2], 0.0]);
        match &f.impostor {
            Some(i) => {
                let l = &i.layout;
                mw.extend([l.centre[0], l.centre[1], l.centre[2], l.radius]);
                mw.extend([l.grid as f32, l.tile as f32, l.atlas_size() as f32, 0.0]);
            }
            None => mw.extend([0.0, 0.0, 0.0, 1.0, 2.0, 1.0, 1.0, 0.0]),
        }
        queue.write_buffer(&mesh_buf, 0, &words_to_bytes(&mw.iter().map(|x| x.to_bits()).collect::<Vec<_>>()));

        let mut enc = device.create_command_encoder(&Default::default());
        if full {
            queue.write_buffer(&visible_buf, 0, &words_to_bytes(&level0));
            queue.write_buffer(&args_buf, 0, &words_to_bytes(&[h.max_cluster_triangles * 3, level0.len() as u32, 0, 0]));
        } else {
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_bind_group(0, &sel_bg, &[]);
            pass.set_pipeline(&reset_p);
            pass.dispatch_workgroups(1, 1, 1);
            pass.set_pipeline(&select_p);
            pass.dispatch_workgroups(n.div_ceil(64), 1, 1);
        }
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &color_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color { r: 0.02, g: 0.03, b: 0.06, a: 1.0 }), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth_view,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(0.0), store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &draw_bg, &[]);
            pass.draw_indirect(&args_buf, 0);
        }
        enc.copy_texture_to_buffer(
            color.as_image_copy(),
            wgpu::TexelCopyBufferInfo { buffer: &readback, layout: wgpu::TexelCopyBufferLayout { offset: 16, bytes_per_row: Some(size * 4), rows_per_image: None } },
            wgpu::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
        );
        enc.copy_buffer_to_buffer(&args_buf, 0, &readback, 0, 16);
        queue.submit([enc.finish()]);
        readback.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let data = readback.slice(..).get_mapped_range().unwrap().to_vec();
        readback.unmap();
        let instances = u32::from_le_bytes(data[4..8].try_into().unwrap());
        (data[16..].to_vec(), instances)
    };

    let save = |name: &str, px: &[u8]| {
        let file = std::fs::File::create(out.join(name)).unwrap();
        let mut e = png::Encoder::new(std::io::BufWriter::new(file), size, size);
        e.set_color(png::ColorType::Rgba);
        e.set_depth(png::BitDepth::Eight);
        e.write_header().unwrap().write_image_data(px).unwrap();
    };

    println!(
        "{{\"source_triangles\":{},\"foliage_triangles\":{},\"clusters\":{},\"threshold_px\":{},\"viewport\":{}, \"rows\":[",
        h.source_triangles, h.foliage_triangles, n, threshold, size
    );
    let distances: Vec<f32> = arg("--distances", "1.5,3,6,12,24,48".to_string()).split(',').map(|v| v.parse().unwrap()).collect();
    let save_all = flag("--save-all");
    for (k, &d) in distances.iter().enumerate() {
        let eye = add(center, scale(dir, d * b[3]));
        let (cut_px, cut_clusters) = render(eye, false, false);
        let (cut_tint, _) = render(eye, false, true);
        let (full_px, _) = render(eye, true, false);
        let cpu_view = View { znear, ..View::new(eye, fovy, size as f32) }.with_frustum(center, 1.0, 1e9);
        let cpu_cut = cut::select_cut(&f, &cpu_view, threshold);
        let cut_tris = cut::cut_triangles(&f, &cpu_cut);
        let (mut differ, mut covered, mut coverage_diff, mut covered_cut) = (0u64, 0u64, 0u64, 0u64);
        let bg = [5u8, 8, 15];
        for (a, c) in cut_px.as_chunks::<4>().0.iter().zip(full_px.chunks_exact(4)) {
            let dmax = (0..3).map(|i| (a[i] as i32 - c[i] as i32).abs()).max().unwrap();
            if dmax > 8 {
                differ += 1;
            }
            let ca = a[..3] != bg[..];
            let cc = c[..3] != bg[..];
            covered += cc as u64;
            covered_cut += ca as u64;
            coverage_diff += (ca != cc) as u64;
        }
        if save_all || k == 0 || k + 1 == distances.len() || [3.0f32, 6.0, 12.0, 24.0, 48.0].contains(&d) {
            save(&format!("d{d}_cut.png"), &cut_px);
            save(&format!("d{d}_clusters.png"), &cut_tint);
            save(&format!("d{d}_full.png"), &full_px);
        }
        let total = (size * size) as f64;
        let cov = covered.max(1) as f64;
        println!(
            "  {{\"distance_radii\":{d},\"gpu_clusters\":{cut_clusters},\"cpu_clusters\":{},\"triangles\":{cut_tris},\"fraction_of_source\":{:.4},\"covered_px\":{covered},\"covered_cut_px\":{covered_cut},\"coverage_error_pct\":{:.2},\"silhouette_xor_pct\":{:.2},\"pixels_differ_pct\":{:.3},\"coverage_differ_pct\":{:.3}}}{}",
            cpu_cut.len(),
            cut_tris as f64 / h.source_triangles as f64,
            (covered_cut as f64 / cov - 1.0) * 100.0,
            coverage_diff as f64 / cov * 100.0,
            differ as f64 / total * 100.0,
            coverage_diff as f64 / total * 100.0,
            if k + 1 < distances.len() { "," } else { "" }
        );
        assert_eq!(cut_clusters as usize, cpu_cut.len(), "GPU and CPU cut sizes differ");
    }
    println!("]}}");
    eprintln!("PNGs in {}", out.display());
}
