//! Отрисовка окна: egui через OpenGL (страница — дочернее окно CEF) или через wgpu
//! (OSR: страница — текстура в том же кадре, что и интерфейс).

use super::osr::Frame;
use super::ui::install_font_fallback;
use egui::{Color32, TextureId};
use egui_glow::{EguiGlow, glow};
use glow::HasContext as _;
use glutin::config::ConfigTemplateBuilder;
use glutin::context::{ContextApi, ContextAttributesBuilder, NotCurrentGlContext as _, PossiblyCurrentContext};
use glutin::display::{GetGlDisplay as _, GlDisplay as _};
use glutin::surface::{GlSurface as _, Surface, SurfaceAttributesBuilder, SwapInterval, WindowSurface};
use glutin_winit::{ApiPreference, DisplayBuilder};
use std::collections::HashMap;
use std::num::NonZeroU32;
use std::sync::Arc;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::ActiveEventLoop;
use winit::raw_window_handle::HasWindowHandle as _;
use winit::window::{Window, WindowAttributes};

fn window_attributes() -> WindowAttributes {
    WindowAttributes::default()
        .with_title("Pilot")
        .with_inner_size(LogicalSize::new(1280.0, 800.0))
        .with_visible(false)
}

fn setup_egui(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    install_font_fallback(ctx);
}

pub enum Gfx {
    Gl(GlGfx),
    Wgpu(WgpuGfx),
}

impl Gfx {
    pub fn new(event_loop: &ActiveEventLoop, osr: bool) -> Self {
        if osr { Self::Wgpu(WgpuGfx::new(event_loop)) } else { Self::Gl(GlGfx::new(event_loop)) }
    }

    pub fn window(&self) -> &Window {
        match self {
            Self::Gl(gfx) => &gfx.window,
            Self::Wgpu(gfx) => &gfx.window,
        }
    }

    pub fn ctx(&self) -> &egui::Context {
        match self {
            Self::Gl(gfx) => &gfx.egui.egui_ctx,
            Self::Wgpu(gfx) => &gfx.ctx,
        }
    }

    pub fn input_mut(&mut self) -> &mut egui::RawInput {
        match self {
            Self::Gl(gfx) => gfx.egui.egui_winit.egui_input_mut(),
            Self::Wgpu(gfx) => gfx.winit.egui_input_mut(),
        }
    }

    /// `true` — egui хочет перерисовку.
    pub fn on_window_event(&mut self, event: &WindowEvent) -> bool {
        match self {
            Self::Gl(gfx) => gfx.egui.on_window_event(&gfx.window, event).repaint,
            Self::Wgpu(gfx) => gfx.winit.on_window_event(&gfx.window, event).repaint,
        }
    }

    pub fn run(&mut self, run_ui: impl FnMut(&mut egui::Ui)) {
        match self {
            Self::Gl(gfx) => gfx.egui.run(&gfx.window, run_ui),
            Self::Wgpu(gfx) => gfx.run(run_ui),
        }
    }

    pub fn present(&mut self, clear: Color32) {
        match self {
            Self::Gl(gfx) => gfx.present(clear),
            Self::Wgpu(gfx) => gfx.present(clear),
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        match self {
            Self::Gl(gfx) => gfx.resize(width, height),
            Self::Wgpu(gfx) => gfx.resize(width, height),
        }
    }
}

pub struct GlGfx {
    egui: EguiGlow,
    gl: Arc<glow::Context>,
    surface: Surface<WindowSurface>,
    context: PossiblyCurrentContext,
    window: Window,
}

impl GlGfx {
    fn new(event_loop: &ActiveEventLoop) -> Self {
        let template = ConfigTemplateBuilder::new()
            .prefer_hardware_accelerated(None)
            .with_depth_size(0)
            .with_stencil_size(0)
            .with_transparency(false);
        let (window, config) = DisplayBuilder::new()
            .with_preference(ApiPreference::FallbackEgl)
            .with_window_attributes(Some(window_attributes()))
            .build(event_loop, template, |mut configs| {
                configs.next().expect("no OpenGL config")
            })
            .expect("failed to create OpenGL config");
        let window = window.expect("window not created");
        let display = config.display();
        let raw_handle = window.window_handle().expect("window handle").as_raw();

        let context = unsafe {
            display
                .create_context(&config, &ContextAttributesBuilder::new().build(Some(raw_handle)))
                .or_else(|_| {
                    let attributes = ContextAttributesBuilder::new()
                        .with_context_api(ContextApi::Gles(None))
                        .build(Some(raw_handle));
                    display.create_context(&config, &attributes)
                })
                .expect("failed to create OpenGL context")
        };

        let size = window.inner_size();
        let surface_attributes = SurfaceAttributesBuilder::<WindowSurface>::new().build(
            raw_handle,
            NonZeroU32::new(size.width).unwrap_or(NonZeroU32::MIN),
            NonZeroU32::new(size.height).unwrap_or(NonZeroU32::MIN),
        );
        let surface = unsafe {
            display
                .create_window_surface(&config, &surface_attributes)
                .expect("failed to create OpenGL surface")
        };
        let context = context.make_current(&surface).expect("make_current failed");
        // Без vsync: swap не должен тормозить UI-поток CEF, он у нас общий.
        let _ = surface.set_swap_interval(&context, SwapInterval::DontWait);

        let gl = Arc::new(unsafe {
            glow::Context::from_loader_function_cstr(|name| display.get_proc_address(name))
        });
        let egui = EguiGlow::new(event_loop, gl.clone(), None, None, true);
        setup_egui(&egui.egui_ctx);

        Self {
            egui,
            gl,
            surface,
            context,
            window,
        }
    }

    fn present(&mut self, clear: Color32) {
        let [red, green, blue, _] = clear.to_normalized_gamma_f32();
        unsafe {
            self.gl.clear_color(red, green, blue, 1.0);
            self.gl.clear(glow::COLOR_BUFFER_BIT);
        }
        self.egui.paint(&self.window);
        self.surface
            .swap_buffers(&self.context)
            .expect("swap_buffers failed");
    }

    fn resize(&self, width: u32, height: u32) {
        if let (Some(width), Some(height)) = (NonZeroU32::new(width), NonZeroU32::new(height)) {
            self.surface.resize(&self.context, width, height);
        }
    }
}

impl Drop for GlGfx {
    fn drop(&mut self) {
        self.egui.destroy();
    }
}

/// Слоты текстур страницы в egui: обновляем, только когда пришёл новый кадр.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum PageSlot {
    View,
    Popup,
    /// Снимок «до» перехода Ctrl+S.
    Before,
}

pub struct WgpuGfx {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    renderer: egui_wgpu::Renderer,
    ctx: egui::Context,
    winit: egui_winit::State,
    shapes: Vec<egui::epaint::ClippedShape>,
    textures: egui::TexturesDelta,
    pixels_per_point: f32,
    pages: HashMap<PageSlot, (TextureId, u64)>,
    window: Arc<Window>,
}

impl WgpuGfx {
    fn new(event_loop: &ActiveEventLoop) -> Self {
        let window = Arc::new(event_loop.create_window(window_attributes()).expect("failed to create window"));
        // DX12: через него cef-rs забирает общие текстуры Chromium (D3D11).
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::DX12,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let surface = instance.create_surface(window.clone()).expect("failed to create surface");
        // Адаптер по умолчанию — тот же, что берёт GPU-процесс Chromium: текстуры общие.
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            compatible_surface: Some(&surface),
            ..Default::default()
        }))
        .expect("no DX12 adapter");
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
            .expect("failed to create device");

        let caps = surface.get_capabilities(&adapter);
        let format = [wgpu::TextureFormat::Bgra8Unorm, wgpu::TextureFormat::Rgba8Unorm]
            .into_iter()
            .find(|format| caps.formats.contains(format))
            .unwrap_or(caps.formats[0]);
        let size = window.inner_size();
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            color_space: wgpu::SurfaceColorSpace::Auto,
            view_formats: vec![],
            alpha_mode: wgpu::CompositeAlphaMode::Auto,
            width: size.width.max(1),
            height: size.height.max(1),
            // Один кадр в очереди: vsync задаёт шаг, задержка ввода минимальна.
            desired_maximum_frame_latency: 1,
            present_mode: wgpu::PresentMode::AutoVsync,
        };
        surface.configure(&device, &config);

        let renderer = egui_wgpu::Renderer::new(&device, format, egui_wgpu::RendererOptions::default());
        let ctx = egui::Context::default();
        setup_egui(&ctx);
        let max_texture_side = device.limits().max_texture_dimension_2d as usize;
        let winit = egui_winit::State::new(
            ctx.clone(),
            egui::ViewportId::ROOT,
            event_loop,
            Some(window.scale_factor() as f32),
            event_loop.system_theme(),
            Some(max_texture_side),
        );

        Self {
            device,
            queue,
            surface,
            config,
            renderer,
            ctx,
            winit,
            shapes: Vec::new(),
            textures: Default::default(),
            pixels_per_point: window.scale_factor() as f32,
            pages: HashMap::new(),
            window,
        }
    }

    /// Текстура кадра страницы для egui; пересоздаётся только при новом кадре.
    pub fn page_texture(&mut self, slot: PageSlot, frame: &Frame) -> TextureId {
        let view = || frame.texture.create_view(&wgpu::TextureViewDescriptor::default());
        match self.pages.get_mut(&slot) {
            Some((id, serial)) if *serial == frame.serial => *id,
            Some((id, serial)) => {
                self.renderer
                    .update_egui_texture_from_wgpu_texture(&self.device, &view(), wgpu::FilterMode::Linear, *id);
                *serial = frame.serial;
                *id
            }
            None => {
                let id = self
                    .renderer
                    .register_native_texture(&self.device, &view(), wgpu::FilterMode::Linear);
                self.pages.insert(slot, (id, frame.serial));
                id
            }
        }
    }

    fn run(&mut self, run_ui: impl FnMut(&mut egui::Ui)) {
        let input = self.winit.take_egui_input(&self.window);
        let output = self.ctx.run_ui(input, run_ui);
        self.winit.handle_platform_output(&self.window, output.platform_output);
        self.shapes = output.shapes;
        self.pixels_per_point = output.pixels_per_point;
        self.textures.append(output.textures_delta);
    }

    fn present(&mut self, clear: Color32) {
        let surface_texture = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(texture) => texture,
            wgpu::CurrentSurfaceTexture::Suboptimal(texture) => {
                self.surface.configure(&self.device, &self.config);
                texture
            }
            _ => {
                self.surface.configure(&self.device, &self.config);
                return;
            }
        };
        let target = surface_texture.texture.create_view(&wgpu::TextureViewDescriptor::default());
        let shapes = std::mem::take(&mut self.shapes);
        let mut textures = std::mem::take(&mut self.textures);
        let primitives = self.ctx.tessellate(shapes, self.pixels_per_point);
        for (id, deltas) in &textures.set {
            for delta in deltas {
                self.renderer.update_texture(&self.device, &self.queue, *id, delta);
            }
        }
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [self.config.width, self.config.height],
            pixels_per_point: self.pixels_per_point,
        };
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let buffers = self
            .renderer
            .update_buffers(&self.device, &self.queue, &mut encoder, &primitives, &screen);
        let [red, green, blue, _] = clear.to_normalized_gamma_f32();
        {
            let mut pass = encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &target,
                        resolve_target: None,
                        depth_slice: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color {
                                r: f64::from(red),
                                g: f64::from(green),
                                b: f64::from(blue),
                                a: 1.0,
                            }),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    ..Default::default()
                })
                .forget_lifetime();
            self.renderer.render(&mut pass, &primitives, &screen);
        }
        self.queue.submit(buffers.into_iter().chain([encoder.finish()]));
        self.window.pre_present_notify();
        self.queue.present(surface_texture);
        for id in &textures.free {
            self.renderer.free_texture(id);
        }
        // Всё применено: без `clear` egui считает изменения потерянными и паникует.
        textures.clear();
    }

    fn resize(&mut self, width: u32, height: u32) {
        if width > 0 && height > 0 {
            self.config.width = width;
            self.config.height = height;
            self.surface.configure(&self.device, &self.config);
        }
    }
}
