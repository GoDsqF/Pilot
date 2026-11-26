//! Видеокарта: выбираем её до запуска Chromium и отдаём ему ту же (`--use-adapter-luid`),
//! иначе на ноутбуке с двумя GPU общие текстуры кадров не откроются. Без пригодной видеокарты —
//! WARP (DX12 на процессоре) и кадры страниц в памяти.

use super::engine::AppEvent;
use std::sync::atomic::{AtomicU64, Ordering};
use winit::event_loop::EventLoopProxy;

#[cfg(target_os = "windows")]
const BACKENDS: wgpu::Backends = wgpu::Backends::DX12;
#[cfg(not(target_os = "windows"))]
const BACKENDS: wgpu::Backends = wgpu::Backends::PRIMARY;

/// Номер устройства: события потери от прежних устройств пропускаем.
static GENERATION: AtomicU64 = AtomicU64::new(0);
/// Номер последнего потерянного устройства.
static LOST: AtomicU64 = AtomicU64::new(0);

/// Идентификатор адаптера Windows, как его ждёт `--use-adapter-luid`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Luid {
    pub high: i32,
    pub low: u32,
}

impl Luid {
    pub fn switch_value(self) -> String {
        format!("{},{}", self.high, self.low)
    }
}

#[derive(Clone)]
pub struct Gpu {
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub luid: Option<Luid>,
    /// Кадры страниц общими текстурами видеокарты; иначе Chromium отдаёт их в памяти (`on_paint`).
    pub shared_textures: bool,
    pub generation: u64,
}

/// Выбранная видеокарта без устройства: её номер нужен Chromium до запуска, а устройство
/// создаётся ~70 мс — его открываем в другом потоке, пока Chromium запускается.
pub struct Picked {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    software: bool,
    pub luid: Option<Luid>,
}

impl Picked {
    pub fn open(self, proxy: &EventLoopProxy<AppEvent>) -> Gpu {
        let Self { instance, adapter, software, luid } = self;
        let info = adapter.get_info();
        // Умолчания wgpu — для игр, и платим за них памятью процесса (замер с NVIDIA, −208 МБ из 381):
        // куча дескрипторов на миллион (окну хватает сотен: дескриптор на текстуру egui) и блоки
        // памяти по 64–128 МБ сразу при запуске.
        let descriptor = wgpu::DeviceDescriptor {
            required_limits: wgpu::Limits { max_non_sampler_bindings: 16_384, ..Default::default() },
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            ..Default::default()
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&descriptor))
            .expect("failed to create GPU device");

        let generation = GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
        let lost = proxy.clone();
        device.set_device_lost_callback(move |reason, message| {
            crate::log!("GPU device lost ({reason:?}): {message}");
            LOST.store(generation, Ordering::Relaxed);
            let _ = lost.send_event(AppEvent::GpuLost(generation));
        });
        // По умолчанию wgpu паникует на любой ошибке; после потери устройства они ожидаемы.
        device.on_uncaptured_error(std::sync::Arc::new(|error| crate::log!("GPU error: {error}")));

        let hardware = info.device_type != wgpu::DeviceType::Cpu;
        let shared_textures = !software && hardware && cfg!(target_os = "windows");
        crate::log!(
            "GPU: {} ({:?}, {:?}), luid {:?}, shared textures: {shared_textures}",
            info.name, info.device_type, info.backend, luid
        );
        Gpu {
            instance,
            adapter,
            device,
            queue,
            luid,
            shared_textures,
            generation,
        }
    }
}

impl Gpu {
    /// `software` — как без видеокарты: WARP и кадры в памяти. `prefer` — адаптер прежнего устройства.
    pub fn pick(software: bool, prefer: Option<Luid>) -> Picked {
        let mut descriptor = wgpu::InstanceDescriptor {
            backends: BACKENDS,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        };
        // Иначе wgpu берёт `dxcompiler.dll` из папки программы — это сборка Chromium без `dxil.dll`,
        // и WARP теряет устройство на первом же шейдере. FXC есть в любой Windows.
        descriptor.backend_options.dx12.shader_compiler = wgpu::Dx12Compiler::Fxc;
        // Цепочка показа через DirectComposition: окно может быть прозрачным. На переходе в
        // полноэкранный режим и обратно за будущим и прежним окном виден рабочий стол.
        descriptor.backend_options.dx12.presentation_system = wgpu::Dx12SwapchainKind::DxgiFromVisual;
        let instance = wgpu::Instance::new(descriptor);
        let adapter = pick_adapter(&instance, software, prefer);
        let luid = adapter_luid(&adapter);
        Picked { instance, adapter, software, luid }
    }

    pub fn new(software: bool, prefer: Option<Luid>, proxy: &EventLoopProxy<AppEvent>) -> Self {
        Self::pick(software, prefer).open(proxy)
    }

    pub fn is_current(generation: u64) -> bool {
        GENERATION.load(Ordering::Relaxed) == generation
    }

    pub fn is_lost(generation: u64) -> bool {
        LOST.load(Ordering::Relaxed) == generation
    }
}

fn pick_adapter(instance: &wgpu::Instance, software: bool, prefer: Option<Luid>) -> wgpu::Adapter {
    if !software {
        if let Some(luid) = prefer {
            let adapters = pollster::block_on(instance.enumerate_adapters(BACKENDS));
            if let Some(adapter) = adapters.into_iter().find(|adapter| adapter_luid(adapter) == Some(luid)) {
                return adapter;
            }
        }
        // Без предпочтения — первый адаптер системы: его же берёт Chromium и настройка «Графика» Windows.
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()));
        if let Ok(adapter) = adapter {
            return adapter;
        }
    }
    pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        force_fallback_adapter: true,
        ..Default::default()
    }))
    .expect("no GPU adapter, not even the software one")
}

#[cfg(target_os = "windows")]
fn adapter_luid(adapter: &wgpu::Adapter) -> Option<Luid> {
    use wgpu::hal::api::Dx12;
    // SAFETY: только читаем описание адаптера.
    let hal = unsafe { adapter.as_hal::<Dx12>() }?;
    let desc = unsafe { hal.raw_adapter().GetDesc1() }.ok()?;
    Some(Luid {
        high: desc.AdapterLuid.HighPart,
        low: desc.AdapterLuid.LowPart,
    })
}

#[cfg(not(target_os = "windows"))]
fn adapter_luid(_adapter: &wgpu::Adapter) -> Option<Luid> {
    None
}
