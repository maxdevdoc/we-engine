//! The WGSL cut shader (`shaders/cluster_select.wgsl`) must select exactly the clusters the CPU
//! reference selects. Runs on the native GPU (Metal on macOS); skipped if no adapter is available.
//! Also validates `shaders/cluster_draw.wgsl` by building its render pipeline.
#![allow(clippy::chunks_exact_to_as_chunks)]

use wgpu::util::DeviceExt;
use we_cluster::cut::{View, in_frustum, lod_selected_streaming, projected_error_px};
use we_cluster::format::{CLUSTER_BYTES, WeclFile};
use we_cluster::mesh::{add, normalize_or, scale};
use we_cluster::procgen::{Kind, Rng, generate};
use we_cluster::{BuildOptions, build_wecl};

const SELECT_WGSL: &str = include_str!("../shaders/cluster_select.wgsl");
const DRAW_WGSL: &str = include_str!("../shaders/cluster_draw.wgsl");

fn gpu() -> Option<(wgpu::Device, wgpu::Queue)> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapter = futures_lite::future::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).ok()?;
    eprintln!("adapter: {:?}", adapter.get_info().name);
    futures_lite::future::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("we-cluster test"),
        required_limits: wgpu::Limits::downlevel_defaults(),
        ..Default::default()
    }))
    .ok()
}

fn storage_entry(binding: u32, read_only: bool, vis: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: vis,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

fn uniform_entry(binding: u32, vis: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: vis,
        ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
        count: None,
    }
}

fn view_uniform(v: &View, threshold: f32, cluster_count: u32, finest: u32, max_tris: u32) -> Vec<u8> {
    let mut w: Vec<u32> = Vec::with_capacity(36);
    w.extend(v.eye.map(f32::to_bits));
    w.push(v.proj_scale.to_bits());
    w.push(v.viewport_height.to_bits());
    w.push(v.znear.to_bits());
    w.push(threshold.to_bits());
    w.push(cluster_count);
    let planes = v.frustum.unwrap_or([[0.0; 4]; 6]);
    for p in planes {
        w.extend(p.map(f32::to_bits));
    }
    w.push(finest);
    w.push(v.frustum.is_some() as u32);
    w.push(max_tris);
    w.push(0);
    assert_eq!(w.len() * 4, 144);
    w.iter().flat_map(|x| x.to_le_bytes()).collect()
}

/// How close a cluster is to flipping (relative margin of the nearest decision boundary).
fn margin(v: &View, f: &WeclFile, ci: usize, t: f32) -> f32 {
    let c = &f.clusters[ci];
    let mut m = f32::INFINITY;
    for b in [&c.lod, &c.parent] {
        let p = projected_error_px(v, b);
        if p.is_finite() {
            m = m.min(((p - t) / t).abs());
        }
    }
    if let Some(planes) = &v.frustum {
        for p in planes {
            let s = c.cull;
            let d = p[0] * s[0] + p[1] * s[1] + p[2] * s[2] + p[3] + s[3];
            m = m.min(d.abs() / s[3].max(1e-6));
        }
    }
    m
}

#[test]
fn gpu_cut_matches_cpu_reference() {
    let Some((device, queue)) = gpu() else {
        eprintln!("SKIP: no GPU adapter");
        return;
    };
    let mut mesh = generate(Kind::Rock, 200_000, 11);
    let (bytes, _) = build_wecl(&mut mesh, &BuildOptions::default()).unwrap();
    let f = WeclFile::parse(&bytes).unwrap();
    let n = f.clusters.len() as u32;
    let h = &f.header;
    let cluster_bytes = &bytes[h.clusters_offset as usize..h.clusters_offset as usize + n as usize * CLUSTER_BYTES];

    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("cluster_select"),
        source: wgpu::ShaderSource::Wgsl(SELECT_WGSL.into()),
    });
    let cs = wgpu::ShaderStages::COMPUTE;
    let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &[storage_entry(0, true, cs), uniform_entry(1, cs), storage_entry(2, false, cs), storage_entry(3, false, cs)],
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[Some(&bgl)],
        immediate_size: 0,
    });
    let pipe = |entry: &str| {
        device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some(entry),
            layout: Some(&layout),
            module: &module,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            cache: None,
        })
    };
    let (reset, select) = (pipe("reset_args"), pipe("select_clusters"));

    let clusters_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("clusters"),
        contents: cluster_bytes,
        usage: wgpu::BufferUsages::STORAGE,
    });
    let view_buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("view"),
        size: 144,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let vis_size = n as u64 * 4;
    let visible_buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("visible"),
        size: vis_size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let args_buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("args"),
        size: 16,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::INDIRECT | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size: vis_size + 16,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &bgl,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: clusters_buf.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: view_buf.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 2, resource: visible_buf.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 3, resource: args_buf.as_entire_binding() },
        ],
    });

    let b = h.bounds;
    let center = [b[0], b[1], b[2]];
    let mut rng = Rng::new(5);
    let (mut runs, mut exact, mut borderline, mut total_selected) = (0, 0, 0usize, 0usize);
    for i in 0..120 {
        let dir = normalize_or([rng.range(-1.0, 1.0), rng.range(-1.0, 1.0), rng.range(-1.0, 1.0)], [0.0, 0.0, 1.0]);
        let eye = add(center, scale(dir, b[3] * 2f32.powf(rng.range(-0.5, 7.0))));
        let mut v = View::new(eye, rng.range(40.0, 80.0).to_radians(), 1080.0);
        if i % 2 == 0 {
            // Look somewhere near the mesh so the frustum cuts through it.
            let target = add(center, [rng.range(-1.0, 1.0) * b[3], rng.range(-1.0, 1.0) * b[3], rng.range(-1.0, 1.0) * b[3]]);
            v = v.with_frustum(target, 16.0 / 9.0, 1e6);
        }
        let t = [0.5f32, 1.0, 2.0, 8.0][i % 4];
        let finest = [0u8, 0, 0, 2][i % 4];

        queue.write_buffer(&view_buf, 0, &view_uniform(&v, t, n, finest as u32, h.max_cluster_triangles));
        let mut enc = device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_bind_group(0, &bg, &[]);
            pass.set_pipeline(&reset);
            pass.dispatch_workgroups(1, 1, 1);
            pass.set_pipeline(&select);
            pass.dispatch_workgroups(n.div_ceil(64), 1, 1);
        }
        enc.copy_buffer_to_buffer(&args_buf, 0, &readback, 0, 16);
        enc.copy_buffer_to_buffer(&visible_buf, 0, &readback, 16, vis_size);
        queue.submit([enc.finish()]);
        readback.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let words: Vec<u32> = {
            let data = readback.slice(..).get_mapped_range().unwrap();
            data.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect()
        };
        readback.unmap();

        assert_eq!(words[0], h.max_cluster_triangles * 3, "indirect vertex_count");
        let count = words[1] as usize;
        let mut gpu_sel: Vec<u32> = words[4..4 + count].to_vec();
        gpu_sel.sort_unstable();
        let cpu_sel: Vec<u32> = (0..n)
            .filter(|&ci| {
                let c = &f.clusters[ci as usize];
                lod_selected_streaming(&v, c, t, finest) && in_frustum(&v, c.cull)
            })
            .collect();
        runs += 1;
        total_selected += cpu_sel.len();
        if gpu_sel == cpu_sel {
            exact += 1;
            continue;
        }
        // Allow only float-rounding flips right at a decision boundary.
        let only_gpu = gpu_sel.iter().filter(|x| cpu_sel.binary_search(x).is_err());
        let only_cpu = cpu_sel.iter().filter(|x| gpu_sel.binary_search(x).is_err());
        for &ci in only_gpu.chain(only_cpu) {
            let m = margin(&v, &f, ci as usize, t);
            assert!(m < 1e-5, "view {i}: cluster {ci} differs between GPU and CPU (margin {m})");
            borderline += 1;
        }
    }
    eprintln!("gpu cut: {runs} views, {exact} bit-exact, {borderline} borderline flips, {total_selected} clusters selected in total");
    assert!(exact * 10 >= runs * 9);
}

#[test]
fn draw_shader_validates() {
    let Some((device, _queue)) = gpu() else {
        eprintln!("SKIP: no GPU adapter");
        return;
    };
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("cluster_draw"),
        source: wgpu::ShaderSource::Wgsl(DRAW_WGSL.into()),
    });
    let vs = wgpu::ShaderStages::VERTEX;
    let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &[
            storage_entry(0, true, vs),
            storage_entry(1, true, vs),
            storage_entry(2, true, vs),
            storage_entry(3, true, vs),
            uniform_entry(4, vs | wgpu::ShaderStages::FRAGMENT),
        ],
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[Some(&bgl)],
        immediate_size: 0,
    });
    let _pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("cluster_draw"),
        layout: Some(&layout),
        vertex: wgpu::VertexState { module: &module, entry_point: Some("vs_main"), compilation_options: Default::default(), buffers: &[] },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::TextureFormat::Rgba8Unorm.into())],
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    });
}

#[test]
fn foliage_draw_shader_validates() {
    // `cluster_draw_foliage.wgsl` (flags, hemi-octahedral impostor billboard, hashed alpha test):
    // naga validation + a render pipeline with its 8 bindings. The full render runs in
    // `examples/render_cut.rs --kind tree` (decision 0006).
    let Some((device, _queue)) = gpu() else {
        eprintln!("SKIP: no GPU adapter");
        return;
    };
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("cluster_draw_foliage"),
        source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/cluster_draw_foliage.wgsl").into()),
    });
    let vs = wgpu::ShaderStages::VERTEX;
    let fs = wgpu::ShaderStages::FRAGMENT;
    let tex = |binding| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: fs,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    };
    let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &[
            storage_entry(0, true, vs),
            storage_entry(1, true, vs),
            storage_entry(2, true, vs),
            storage_entry(3, true, vs),
            uniform_entry(4, vs | fs),
            tex(5),
            tex(6),
            wgpu::BindGroupLayoutEntry { binding: 7, visibility: fs, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
        ],
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&bgl)], immediate_size: 0 });
    let _pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("cluster_draw_foliage"),
        layout: Some(&layout),
        vertex: wgpu::VertexState { module: &module, entry_point: Some("vs_main"), compilation_options: Default::default(), buffers: &[] },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::TextureFormat::Rgba8Unorm.into())],
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    });
}
