//! Отрисовка окна через wgpu: страница (текстура кадра Chromium) и интерфейс egui в одном кадре.

use super::gpu::Gpu;
use super::osr::Frame;
use super::ui::install_font_fallback;
use egui::{Color32, TextureId};
use std::collections::HashMap;
use std::sync::Arc;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::ActiveEventLoop;
use winit::window::{Window, WindowAttributes};

fn window_attributes() -> WindowAttributes {
    let attributes = WindowAttributes::default()
        .with_title("Pilot")
        .with_inner_size(LogicalSize::new(1280.0, 800.0))
        .with_visible(false);
    // Перетаскивание принимает своя цель OLE (`dnd`): у winit нет координат.
    #[cfg(target_os = "windows")]
    let attributes = {
        use winit::platform::windows::WindowAttributesExtWindows as _;
        // Без своей поверхности GDI: прозрачные места окна (`present` с прозрачным цветом) прозрачны.
        attributes.with_drag_and_drop(false).with_no_redirection_bitmap(true)
    };
    // `PILOT_TEST_OFFSCREEN=1` (тесты): окно за краем экрана, без фокуса и значка на панели задач —
    // человек за компьютером его не видит и не теряет своё окно. Снимки (`PrintWindow`) и посланный
    // ввод работают и так.
    #[cfg(target_os = "windows")]
    let attributes = if std::env::var_os("PILOT_TEST_OFFSCREEN").is_some_and(|value| value == "1") {
        use winit::platform::windows::WindowAttributesExtWindows as _;
        attributes.with_position(winit::dpi::PhysicalPosition::new(-30_000, -30_000)).with_active(false).with_skip_taskbar(true)
    } else {
        attributes
    };
    attributes
}

/// Шторка (`Gfx::cover`): без рамки, без значка на панели задач, всегда над нашим окном.
fn curtain_attributes(owner: &Window) -> WindowAttributes {
    use winit::platform::windows::WindowAttributesExtWindows as _;
    WindowAttributes::default()
        .with_title("Pilot")
        .with_decorations(false)
        .with_resizable(false)
        .with_visible(false)
        .with_drag_and_drop(false)
        .with_no_redirection_bitmap(true)
        .with_skip_taskbar(true)
        .with_owner_window(super::platform::hwnd(owner) as isize)
}

/// Окно поверх нашего с копией последнего кадра, пока наше меняет размер. Иначе система на
/// кадр-другой покажет окно нового размера со старым кадром, сдвинутым: на 240 Гц смена размера
/// с новым кадром (~6 мс) не успевает в один кадр экрана, и никакой порядок вызовов не спасает.
struct Curtain {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
}

/// Последний показанный кадр — для шторки.
struct Shown {
    primitives: Vec<egui::ClippedPrimitive>,
    size: [u32; 2],
    pixels_per_point: f32,
    clear: Color32,
}

fn setup_egui(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    install_font_fallback(ctx);
}

/// Слоты текстур страницы в egui: обновляем, только когда пришёл новый кадр.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum PageSlot {
    View,
    Popup,
    /// Снимок «до» перехода Ctrl+S.
    Before,
    /// Панель разделения, по номеру слева направо.
    Pane(u8),
}

pub struct Gfx {
    pub gpu: Gpu,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    renderer: egui_wgpu::Renderer,
    ctx: egui::Context,
    winit: egui_winit::State,
    shapes: Vec<egui::epaint::ClippedShape>,
    textures: egui::TexturesDelta,
    pixels_per_point: f32,
    /// Кадр держим, пока он привязан к слоту: его текстуру запас (`import_win::Pool`) не перезапишет.
    pages: HashMap<PageSlot, (TextureId, Frame)>,
    /// Копии текстур egui (шрифты, фавиконки): после потери видеокарты загружаем их заново.
    mirror: HashMap<TextureId, (egui::ColorImage, egui::TextureOptions)>,
    window: Arc<Window>,
    curtain: Option<Curtain>,
    shown: Option<Shown>,
}

/// Настраивает поверхность окна (цепочка показа появляется здесь) и рисовальщик egui на `gpu`.
fn configure(gpu: &Gpu, surface: &wgpu::Surface<'static>, window: &Window) -> (wgpu::SurfaceConfiguration, egui_wgpu::Renderer) {
    if !gpu.adapter.is_surface_supported(surface) {
        crate::log!("GPU adapter reports the window surface as unsupported");
    }
    let caps = surface.get_capabilities(&gpu.adapter);
    let format = [wgpu::TextureFormat::Bgra8Unorm, wgpu::TextureFormat::Rgba8Unorm]
        .into_iter()
        .find(|format| caps.formats.contains(format))
        .or_else(|| caps.formats.first().copied())
        .unwrap_or(wgpu::TextureFormat::Bgra8Unorm);
    let size = window.inner_size();
    let config = wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        format,
        color_space: wgpu::SurfaceColorSpace::Auto,
        view_formats: vec![],
        alpha_mode: if caps.alpha_modes.contains(&wgpu::CompositeAlphaMode::PreMultiplied) {
            wgpu::CompositeAlphaMode::PreMultiplied
        } else {
            wgpu::CompositeAlphaMode::Opaque
        },
        width: size.width.max(1),
        height: size.height.max(1),
        // Один кадр в очереди: vsync задаёт шаг, задержка ввода минимальна.
        desired_maximum_frame_latency: 1,
        present_mode: wgpu::PresentMode::AutoVsync,
    };
    surface.configure(&gpu.device, &config);
    let renderer = egui_wgpu::Renderer::new(&gpu.device, format, egui_wgpu::RendererOptions::default());
    (config, renderer)
}

/// Изменение текстуры egui — и в копию.
fn mirror_delta(
    mirror: &mut HashMap<TextureId, (egui::ColorImage, egui::TextureOptions)>,
    id: TextureId,
    delta: &egui::epaint::ImageDelta,
) {
    let egui::ImageData::Color(image) = &delta.image;
    let Some([x, y]) = delta.pos else {
        mirror.insert(id, (image.as_ref().clone(), delta.options));
        return;
    };
    let Some((full, _)) = mirror.get_mut(&id) else {
        return;
    };
    let [width, height] = image.size;
    if x + width > full.size[0] || y + height > full.size[1] {
        return;
    }
    for row in 0..height {
        let to = (y + row) * full.size[0] + x;
        full.pixels[to..to + width].copy_from_slice(&image.pixels[row * width..(row + 1) * width]);
    }
}

/// Кадр egui на `target`.
fn draw(
    gpu: &Gpu,
    renderer: &mut egui_wgpu::Renderer,
    target: &wgpu::TextureView,
    primitives: &[egui::ClippedPrimitive],
    size: [u32; 2],
    pixels_per_point: f32,
    clear: Color32,
) {
    let screen = egui_wgpu::ScreenDescriptor { size_in_pixels: size, pixels_per_point };
    let mut encoder = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let buffers = renderer.update_buffers(&gpu.device, &gpu.queue, &mut encoder, primitives, &screen);
    // egui смешивает с предумноженной альфой, `Color32` хранит так же.
    let [red, green, blue, alpha] = clear.to_normalized_gamma_f32();
    {
        let mut pass = encoder
            .begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: f64::from(red),
                            g: f64::from(green),
                            b: f64::from(blue),
                            a: f64::from(alpha),
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            })
            .forget_lifetime();
        renderer.render(&mut pass, primitives, &screen);
    }
    gpu.queue.submit(buffers.into_iter().chain([encoder.finish()]));
}

impl Gfx {
    pub fn new(event_loop: &ActiveEventLoop, gpu: Gpu) -> Self {
        let window = Arc::new(event_loop.create_window(window_attributes()).expect("failed to create window"));
        super::platform::hide_title_bar(&window);
        super::platform::set_app_icon(&window);
        let surface = gpu.instance.create_surface(window.clone()).expect("failed to create surface");
        let (config, renderer) = configure(&gpu, &surface, &window);
        let ctx = egui::Context::default();
        setup_egui(&ctx);
        let max_texture_side = gpu.device.limits().max_texture_dimension_2d as usize;
        let winit = egui_winit::State::new(
            ctx.clone(),
            egui::ViewportId::ROOT,
            event_loop,
            Some(window.scale_factor() as f32),
            event_loop.system_theme(),
            Some(max_texture_side),
        );

        let curtain = event_loop.create_window(curtain_attributes(&window)).ok().and_then(|curtain| {
            let curtain = Arc::new(curtain);
            let surface = gpu.instance.create_surface(curtain.clone()).ok()?;
            Some(Curtain { window: curtain, surface, config: config.clone() })
        });

        Self {
            gpu,
            surface,
            config,
            renderer,
            ctx,
            winit,
            shapes: Vec::new(),
            textures: Default::default(),
            pixels_per_point: window.scale_factor() as f32,
            pages: HashMap::new(),
            mirror: HashMap::new(),
            window,
            curtain,
            shown: None,
        }
    }

    pub fn window_arc(&self) -> Arc<Window> {
        self.window.clone()
    }

    pub fn is_curtain(&self, id: winit::window::WindowId) -> bool {
        self.curtain.as_ref().is_some_and(|curtain| curtain.window.id() == id)
    }

    /// Шторка с последним кадром точно поверх окна (`rect` — его клиентская область на экране,
    /// физические пиксели). `false` — показать нечего, окно меняет размер без неё.
    pub fn cover(&mut self, rect: egui::Rect) -> bool {
        let (Some(curtain), Some(shown)) = (&mut self.curtain, &self.shown) else {
            return false;
        };
        if shown.size != [rect.width().round() as u32, rect.height().round() as u32] {
            return false;
        }
        curtain.config.width = shown.size[0];
        curtain.config.height = shown.size[1];
        curtain.surface.configure(&self.gpu.device, &curtain.config);
        let wgpu::CurrentSurfaceTexture::Success(texture) = curtain.surface.get_current_texture() else {
            return false;
        };
        let target = texture.texture.create_view(&wgpu::TextureViewDescriptor::default());
        draw(&self.gpu, &mut self.renderer, &target, &shown.primitives, shown.size, shown.pixels_per_point, shown.clear);
        self.gpu.queue.present(texture);
        super::platform::show_curtain(&curtain.window, rect);
        true
    }

    pub fn uncover(&self) {
        if let Some(curtain) = &self.curtain {
            super::platform::hide_curtain(&curtain.window);
        }
    }

    /// После потери видеокарты: всё, что жило на старом устройстве, создаём на новом.
    pub fn rebuild(&mut self, gpu: Gpu) {
        self.pages.clear();
        // Старая поверхность держит цепочку показа окна: заменяем её до настройки новой.
        self.surface = gpu.instance.create_surface(self.window.clone()).expect("failed to create surface");
        let (config, renderer) = configure(&gpu, &self.surface, &self.window);
        self.config = config;
        self.renderer = renderer;
        if let Some(curtain) = &mut self.curtain {
            if let Ok(surface) = gpu.instance.create_surface(curtain.window.clone()) {
                curtain.surface = surface;
            }
        }
        self.shown = None;
        self.gpu = gpu;
        for (id, (image, options)) in &self.mirror {
            let delta = egui::epaint::ImageDelta::full(image.clone(), *options);
            self.renderer.update_texture(&self.gpu.device, &self.gpu.queue, *id, &delta);
        }
    }

    /// Текстура кадра страницы для egui; пересоздаётся только при новом кадре.
    pub fn page_texture(&mut self, slot: PageSlot, frame: &Frame) -> TextureId {
        let view = || frame.texture.create_view(&wgpu::TextureViewDescriptor::default());
        match self.pages.get_mut(&slot) {
            Some((id, bound)) if bound.serial == frame.serial => *id,
            Some((id, bound)) => {
                self.renderer
                    .update_egui_texture_from_wgpu_texture(&self.gpu.device, &view(), wgpu::FilterMode::Linear, *id);
                *bound = frame.clone();
                *id
            }
            None => {
                let id = self
                    .renderer
                    .register_native_texture(&self.gpu.device, &view(), wgpu::FilterMode::Linear);
                self.pages.insert(slot, (id, frame.clone()));
                id
            }
        }
    }

    /// Панелей разделения сейчас `count`: кадры остальных слотов панелей отпускаем.
    pub fn keep_panes(&mut self, count: usize) {
        let extra = |slot: &PageSlot| matches!(slot, PageSlot::Pane(index) if usize::from(*index) >= count);
        let ids: Vec<TextureId> = self.pages.iter().filter(|(slot, _)| extra(slot)).map(|(_, (id, _))| *id).collect();
        for id in &ids {
            self.renderer.free_texture(id);
        }
        self.pages.retain(|slot, _| !extra(slot));
    }

    pub fn window(&self) -> &Window {
        &self.window
    }

    pub fn ctx(&self) -> &egui::Context {
        &self.ctx
    }

    pub fn input_mut(&mut self) -> &mut egui::RawInput {
        self.winit.egui_input_mut()
    }

    /// `true` — egui хочет перерисовку.
    pub fn on_window_event(&mut self, event: &WindowEvent) -> bool {
        self.winit.on_window_event(&self.window, event).repaint
    }

    /// `page_ime`: клавиатура у страницы, IME включён, окно вариантов у этой точки.
    /// Поле ввода egui в фокусе важнее.
    pub fn run(&mut self, run_ui: impl FnMut(&mut egui::Ui), page_ime: Option<egui::Rect>) {
        let input = self.winit.take_egui_input(&self.window);
        let mut output = self.ctx.run_ui(input, run_ui);
        if output.platform_output.ime.is_none() {
            output.platform_output.ime = page_ime.map(|rect| egui::output::IMEOutput {
                purpose: egui::IMEPurpose::Normal,
                rect,
                cursor_rect: rect,
                should_interrupt_composition: false,
            });
        }
        self.winit.handle_platform_output(&self.window, output.platform_output);
        self.shapes = output.shapes;
        self.pixels_per_point = output.pixels_per_point;
        self.textures.append(output.textures_delta);
    }

    pub fn present(&mut self, clear: Color32) {
        // WM_SIZE может прийти несколько раз до кадра. Настраиваем цепочку показа
        // под фактический размер окна: configure ждёт общую очередь GPU.
        let size = self.window.inner_size();
        if size.width > 0 && size.height > 0 && (size.width != self.config.width || size.height != self.config.height) {
            self.config.width = size.width;
            self.config.height = size.height;
            self.surface.configure(&self.gpu.device, &self.config);
        }
        let surface_texture = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(texture) => texture,
            wgpu::CurrentSurfaceTexture::Suboptimal(texture) => {
                self.surface.configure(&self.gpu.device, &self.config);
                texture
            }
            _ => {
                self.surface.configure(&self.gpu.device, &self.config);
                return;
            }
        };
        let target = surface_texture.texture.create_view(&wgpu::TextureViewDescriptor::default());
        let shapes = std::mem::take(&mut self.shapes);
        let mut textures = std::mem::take(&mut self.textures);
        let primitives = self.ctx.tessellate(shapes, self.pixels_per_point);
        for (id, deltas) in &textures.set {
            for delta in deltas {
                self.renderer.update_texture(&self.gpu.device, &self.gpu.queue, *id, delta);
                mirror_delta(&mut self.mirror, *id, delta);
            }
        }
        let size = [self.config.width, self.config.height];
        draw(&self.gpu, &mut self.renderer, &target, &primitives, size, self.pixels_per_point, clear);
        self.shown = Some(Shown { primitives, size, pixels_per_point: self.pixels_per_point, clear });
        self.window.pre_present_notify();
        self.gpu.queue.present(surface_texture);
        for id in &textures.free {
            self.renderer.free_texture(id);
            self.mirror.remove(id);
        }
        // Всё применено: без `clear` egui считает изменения потерянными и паникует.
        textures.clear();
    }
}
