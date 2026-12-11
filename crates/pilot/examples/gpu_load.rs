use std::{collections::VecDeque, error::Error, sync::Arc, time::Instant};

use winit::{
    application::ApplicationHandler,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    window::{Fullscreen, Window, WindowId},
};

const OFFSCREEN_SIZE: u32 = 2048;
const USAGE: &str = "Usage: gpu_load [--ms 12] [--seconds 30] [--depth 2] [--window]";
const SHADER: &str = r"
@group(0) @binding(0) var<uniform> settings: vec4u;

@vertex
fn vs(@builtin(vertex_index) vertex: u32) -> @builtin(position) vec4f {
    let positions = array(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
    return vec4f(positions[vertex], 0.0, 1.0);
}

@fragment
fn fs(@builtin(position) pixel: vec4f) -> @location(0) vec4f {
    var phase = fract(vec3f(pixel.xy, pixel.x + pixel.y) * 0.003);
    for (var i = 0u; i < settings.x; i++) {
        phase = fract(fma(phase, vec3f(1.73, 1.91, 2.11), phase.yzx + vec3f(0.13, 0.29, 0.47)));
    }
    return vec4f(phase, 1.0);
}
";

type Result<T> = std::result::Result<T, Box<dyn Error>>;

struct Options {
    ms: f64,
    seconds: u64,
    depth: u32,
    window: bool,
}

impl Options {
    fn parse() -> Result<Option<Self>> {
        let mut options = Self {
            ms: 12.0,
            seconds: 30,
            depth: 2,
            window: false,
        };
        let mut args = std::env::args().skip(1);
        while let Some(arg) = args.next() {
            let mut value = || args.next().ok_or_else(|| format!("Missing value for {arg}"));
            match arg.as_str() {
                "--ms" => options.ms = value()?.parse()?,
                "--seconds" => options.seconds = value()?.parse()?,
                "--depth" => options.depth = value()?.parse()?,
                "--window" => options.window = true,
                "-h" | "--help" => return Ok(None),
                _ => return Err(format!("Unknown argument {arg}").into()),
            }
        }
        if !options.ms.is_finite() || options.ms <= 0.0 || options.seconds == 0 || options.depth == 0 {
            return Err("--ms, --seconds and --depth must be finite and positive".into());
        }
        Ok(Some(options))
    }
}

struct Renderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    bindings: wgpu::BindGroup,
}

impl Renderer {
    fn new(device: wgpu::Device, queue: wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: None,
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(format.into())],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            }],
        });
        Self {
            device,
            queue,
            pipeline,
            uniform,
            bindings,
        }
    }

    fn draw(&self, view: &wgpu::TextureView) -> wgpu::CommandBuffer {
        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bindings, &[]);
            pass.draw(0..3, 0..1);
        }
        encoder.finish()
    }

    fn wait(&self, submission: wgpu::SubmissionIndex) -> Result<()> {
        self.device.poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: None,
        })?;
        Ok(())
    }

    fn set_iterations(&self, iterations: u32) {
        self.queue.write_buffer(&self.uniform, 0, &iterations.to_le_bytes());
    }

    fn measure(&self, view: &wgpu::TextureView) -> Result<f64> {
        let draw = self.draw(view);
        let start = Instant::now();
        self.wait(self.queue.submit([draw]))?;
        Ok(start.elapsed().as_secs_f64() * 1000.0)
    }

    fn calibrate(&self, view: &wgpu::TextureView, target_ms: f64) -> Result<()> {
        let mut iterations = 1;
        self.set_iterations(iterations);
        self.measure(view)?;
        let mut best = (iterations, f64::INFINITY);
        for _ in 0..16 {
            self.set_iterations(iterations);
            let mut samples = [self.measure(view)?, self.measure(view)?, self.measure(view)?];
            samples.sort_by(f64::total_cmp);
            let ms = samples[1];
            if (ms - target_ms).abs() < (best.1 - target_ms).abs() {
                best = (iterations, ms);
            }
            if ms >= target_ms * 0.95 {
                break;
            }
            let growth = (target_ms / ms).clamp(1.0, 2.0);
            iterations = (f64::from(iterations) * growth).ceil() as u32;
        }
        self.set_iterations(best.0);
        println!(
            "calibrated: {} iterations, {:.2} ms per submit",
            best.0, best.1
        );
        Ok(())
    }
}

struct WindowTarget {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
}

enum Target {
    Offscreen(wgpu::TextureView),
    Window(WindowTarget),
}

struct Load {
    renderer: Renderer,
    target: Target,
    pending: VecDeque<wgpu::SubmissionIndex>,
    depth: usize,
    seconds: u64,
    start: Instant,
    last_report: Instant,
    submits: u64,
}

impl Load {
    fn new(options: &Options, window: Option<Arc<Window>>) -> Result<Self> {
        let mut descriptor = wgpu::InstanceDescriptor {
            backends: if cfg!(target_os = "windows") {
                wgpu::Backends::DX12
            } else {
                wgpu::Backends::PRIMARY
            },
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        };
        descriptor.backend_options.dx12.shader_compiler = wgpu::Dx12Compiler::Fxc;
        let instance = wgpu::Instance::new(descriptor);
        let surface = window
            .as_ref()
            .map(|window| instance.create_surface(window.clone()))
            .transpose()?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            compatible_surface: surface.as_ref(),
            ..Default::default()
        }))?;
        let info = adapter.get_info();
        println!("adapter: {} ({:?})", info.name, info.backend);
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;

        let window_target = if let (Some(window), Some(surface)) = (window, surface) {
            let size = window.inner_size();
            let mut config = surface
                .get_default_config(&adapter, size.width.max(1), size.height.max(1))
                .ok_or("GPU adapter cannot present to the window")?;
            let capabilities = surface.get_capabilities(&adapter);
            config.present_mode = if capabilities.present_modes.contains(&wgpu::PresentMode::Immediate) {
                wgpu::PresentMode::Immediate
            } else {
                wgpu::PresentMode::AutoNoVsync
            };
            config.desired_maximum_frame_latency = options.depth;
            surface.configure(&device, &config);
            Some(WindowTarget {
                window,
                surface,
                config,
            })
        } else {
            None
        };

        // Match the window's pixel count and format without timing presentation.
        let (width, height, format) = window_target.as_ref().map_or(
            (OFFSCREEN_SIZE, OFFSCREEN_SIZE, wgpu::TextureFormat::Rgba8Unorm),
            |target| (target.config.width, target.config.height, target.config.format),
        );
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let renderer = Renderer::new(device, queue, format);
        renderer.calibrate(&view, options.ms)?;
        let target = match window_target {
            Some(target) => Target::Window(target),
            None => Target::Offscreen(view),
        };
        let now = Instant::now();
        Ok(Self {
            renderer,
            target,
            pending: VecDeque::new(),
            depth: options.depth as usize,
            seconds: options.seconds,
            start: now,
            last_report: now,
            submits: 0,
        })
    }

    fn step(&mut self) -> Result<bool> {
        // Retire the oldest draw while the rest of the queue keeps running.
        if self.pending.len() == self.depth {
            self.renderer.wait(self.pending.pop_front().unwrap())?;
        }
        let now = Instant::now();
        let elapsed = (now - self.start).as_secs();
        if elapsed > (self.last_report - self.start).as_secs() {
            let interval = (now - self.last_report).as_secs_f64();
            let rate = self.submits as f64 / interval;
            let avg_ms = if self.submits == 0 { 0.0 } else { 1000.0 / rate };
            println!("load: {rate:.1} submits/s, {avg_ms:.2} ms per submit");
            self.last_report = now;
            self.submits = 0;
        }
        if elapsed >= self.seconds {
            return Ok(false);
        }

        let queue = &self.renderer.queue;
        let submission = match &mut self.target {
            Target::Offscreen(view) => queue.submit([self.renderer.draw(view)]),
            Target::Window(target) => {
                let size = target.window.inner_size();
                if size.width == 0 || size.height == 0 {
                    return Ok(true);
                }
                if size.width != target.config.width || size.height != target.config.height {
                    target.config.width = size.width;
                    target.config.height = size.height;
                    target.surface.configure(&self.renderer.device, &target.config);
                }
                let texture = match target.surface.get_current_texture() {
                    wgpu::CurrentSurfaceTexture::Success(texture)
                    | wgpu::CurrentSurfaceTexture::Suboptimal(texture) => texture,
                    wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                        return Ok(true);
                    }
                    wgpu::CurrentSurfaceTexture::Outdated => {
                        target.surface.configure(&self.renderer.device, &target.config);
                        return Ok(true);
                    }
                    other => return Err(format!("Cannot acquire window frame: {other:?}").into()),
                };
                let view = texture.texture.create_view(&Default::default());
                let submission = queue.submit([self.renderer.draw(&view)]);
                target.window.pre_present_notify();
                queue.present(texture);
                submission
            }
        };
        self.pending.push_back(submission);
        self.submits += 1;
        Ok(true)
    }

    fn finish(mut self) -> Result<()> {
        if let Some(last) = self.pending.pop_back() {
            self.renderer.wait(last)?;
        }
        Ok(())
    }
}

struct WindowApp {
    options: Options,
    load: Option<Load>,
    result: Result<()>,
}

impl ApplicationHandler for WindowApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.load.is_some() {
            return;
        }
        let attributes = Window::default_attributes()
            .with_title("Pilot GPU Load")
            .with_fullscreen(Some(Fullscreen::Borderless(event_loop.primary_monitor())));
        match event_loop
            .create_window(attributes)
            .map_err(Box::<dyn Error>::from)
            .and_then(|window| Load::new(&self.options, Some(Arc::new(window))))
        {
            Ok(load) => self.load = Some(load),
            Err(error) => {
                self.result = Err(error);
                event_loop.exit();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        if matches!(event, WindowEvent::CloseRequested) {
            event_loop.exit();
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(load) = &mut self.load {
            match load.step() {
                Ok(true) => {}
                Ok(false) => event_loop.exit(),
                Err(error) => {
                    self.result = Err(error);
                    event_loop.exit();
                }
            }
        }
    }
}

fn run() -> Result<()> {
    let Some(options) = Options::parse()? else {
        println!("{USAGE}");
        return Ok(());
    };
    if options.window {
        let event_loop = EventLoop::new()?;
        event_loop.set_control_flow(ControlFlow::Poll);
        let mut app = WindowApp {
            options,
            load: None,
            result: Ok(()),
        };
        event_loop.run_app(&mut app)?;
        app.result?;
        if let Some(load) = app.load {
            load.finish()?;
        }
    } else {
        let mut load = Load::new(&options, None)?;
        while load.step()? {}
        load.finish()?;
    }
    Ok(())
}

fn main() -> std::process::ExitCode {
    if let Err(error) = run() {
        eprintln!("gpu_load: {error}");
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}
