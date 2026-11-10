//! Приём кадра страницы на D3D12: общая текстура Chromium копируется в свою. В отличие от
//! `cef::osr_texture_import`, общая текстура не открывается заново на каждый кадр (Chromium
//! ходит по кругу из нескольких — открытые помним, `Pool::shared`), и своя берётся из запаса.
//! Замер (`scripts/tests/run-frames.ps1`, 240 Гц, 1280×831): приём кадра 0,71 → 0,38 мс.

use cef::AcceleratedPaintInfo;
use cef::sys::cef_color_type_t;
use std::sync::Arc;
use wgpu::hal::api::Dx12;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, CompareObjectHandles, DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE};
use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_DIMENSION_TEXTURE2D, ID3D12Resource};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM};
use windows::Win32::System::Threading::GetCurrentProcess;

/// Пока жив — текстура занята кадром (`osr::Frame`), запас её не переиспользует.
pub type Lease = Arc<()>;

/// Сколько свободных текстур держать: одна — под следующий кадр.
const SPARE: usize = 1;

/// Сколько открытых общих текстур помнить и как долго без кадров: дольше — Chromium её, скорее
/// всего, уже бросил (другой размер страницы), а открытая она занимает видеопамять.
const SHARED_MAX: usize = 8;
const SHARED_IDLE: Duration = Duration::from_secs(2);

/// Свой описатель общей текстуры: по нему узнаём её в следующих кадрах.
struct OwnedHandle(HANDLE);

impl OwnedHandle {
    fn duplicate(handle: HANDLE) -> Option<Self> {
        let mut own = HANDLE::default();
        // SAFETY: `handle` действителен на время вызова (кадр CEF); копия — наша, закроет `Drop`.
        unsafe { DuplicateHandle(GetCurrentProcess(), handle, GetCurrentProcess(), &mut own, 0, false, DUPLICATE_SAME_ACCESS) }.ok()?;
        Some(Self(own))
    }

    /// Тот же объект ядра, а не просто то же число: числа описателей система выдаёт повторно.
    fn is_same_object(&self, handle: HANDLE) -> bool {
        // SAFETY: оба описателя действительны; вызов только сравнивает.
        unsafe { CompareObjectHandles(self.0, handle) }.as_bool()
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: описатель наш (`duplicate`), закрывается один раз.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

// SAFETY: описатель ядра — число, им можно пользоваться из любого потока.
unsafe impl Send for OwnedHandle {}

struct Shared {
    handle: OwnedHandle,
    texture: wgpu::Texture,
    used: Instant,
}

#[derive(Default)]
pub struct Pool {
    textures: Vec<(wgpu::Texture, Lease)>,
    shared: Vec<Shared>,
}

impl Pool {
    pub fn clear(&mut self) {
        self.textures.clear();
        self.shared.clear();
    }

    /// Уже открытая общая текстура этого кадра.
    fn shared(&mut self, handle: HANDLE, now: Instant) -> Option<wgpu::Texture> {
        self.shared.retain(|shared| now.duration_since(shared.used) < SHARED_IDLE);
        let shared = self.shared.iter_mut().find(|shared| shared.handle.is_same_object(handle))?;
        shared.used = now;
        Some(shared.texture.clone())
    }

    fn remember(&mut self, handle: HANDLE, texture: &wgpu::Texture, now: Instant) {
        let Some(handle) = OwnedHandle::duplicate(handle) else {
            return;
        };
        if self.shared.len() >= SHARED_MAX {
            if let Some(oldest) = (0..self.shared.len()).min_by_key(|&index| self.shared[index].used) {
                self.shared.swap_remove(oldest);
            }
        }
        self.shared.push(Shared { handle, texture: texture.clone(), used: now });
    }

    /// Свободная текстура такого же размера и формата или новая. Лишние свободные уходят.
    fn take(&mut self, device: &wgpu::Device, size: wgpu::Extent3d, format: wgpu::TextureFormat) -> (wgpu::Texture, Lease) {
        let free = |lease: &Lease| Arc::strong_count(lease) == 1;
        let fits = |texture: &wgpu::Texture| texture.size() == size && texture.format() == format;
        let found = self.textures.iter().position(|(texture, lease)| free(lease) && fits(texture));
        let taken = match found {
            Some(index) => {
                let (texture, lease) = &self.textures[index];
                (texture.clone(), lease.clone())
            }
            None => {
                let texture = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("page frame"),
                    size,
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC,
                    view_formats: &[],
                });
                let lease = Lease::default();
                self.textures.push((texture.clone(), lease.clone()));
                (texture, lease)
            }
        };
        let mut spare = 0;
        self.textures.retain(|(texture, lease)| {
            if !free(lease) {
                return true;
            }
            spare += 1;
            fits(texture) && spare <= SPARE
        });
        taken
    }
}

/// `None` — устройство не D3D12: кадр принимает `cef::osr_texture_import`.
///
/// # Safety
/// `info` — кадр из `on_accelerated_paint`, вызов — до выхода из обработчика; устройство на том
/// же адаптере, что GPU-процесс Chromium.
pub unsafe fn import(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    info: &AcceleratedPaintInfo,
    pool: &mut Pool,
) -> Option<Result<(wgpu::Texture, Lease), String>> {
    let hal = unsafe { device.as_hal::<Dx12>() }?;
    Some(unsafe { copy(device, queue, &hal, info, pool) })
}

unsafe fn copy(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    hal: &<Dx12 as wgpu::hal::Api>::Device,
    info: &AcceleratedPaintInfo,
    pool: &mut Pool,
) -> Result<(wgpu::Texture, Lease), String> {
    let handle = info.shared_texture_handle;
    if handle.is_null() {
        return Err("null shared texture handle".to_owned());
    }
    let (Ok(width), Ok(height)) = (u32::try_from(info.extra.coded_size.width), u32::try_from(info.extra.coded_size.height)) else {
        return Err("negative frame size".to_owned());
    };
    let limit = device.limits().max_texture_dimension_2d;
    if width == 0 || height == 0 || width > limit || height > limit {
        return Err(format!("frame size {width}x{height}"));
    }
    let (format, native) = match *info.format.as_ref() {
        cef_color_type_t::CEF_COLOR_TYPE_BGRA_8888 => (wgpu::TextureFormat::Bgra8Unorm, DXGI_FORMAT_B8G8R8A8_UNORM),
        cef_color_type_t::CEF_COLOR_TYPE_RGBA_8888 => (wgpu::TextureFormat::Rgba8Unorm, DXGI_FORMAT_R8G8B8A8_UNORM),
        other => return Err(format!("frame format {other:?}")),
    };

    let size = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
    let now = Instant::now();
    let handle = HANDLE(handle);
    // Запомненная текстура — тот же объект, но описывает кадр другой процесс: размер и формат сверяем.
    let known = pool.shared(handle, now).filter(|texture| texture.size() == size && texture.format() == format);
    let source = match known {
        Some(texture) => texture,
        None => {
            let texture = unsafe { open(device, hal, handle, size, format, native) }?;
            pool.remember(handle, &texture, now);
            texture
        }
    };

    let (target, lease) = pool.take(device, size, format);
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("page frame copy") });
    encoder.copy_texture_to_texture(source.as_image_copy(), target.as_image_copy(), size);
    encoder.transition_resources(
        std::iter::empty(),
        std::iter::once(wgpu::TextureTransition { texture: &source, selector: None, state: wgpu::TextureUses::PRESENT }),
    );
    let submission = queue.submit([encoder.finish()]);
    // После выхода из обработчика Chromium рисует в эту текстуру следующий кадр: ждём конца копии.
    loop {
        match device.poll(wgpu::PollType::Wait { submission_index: Some(submission.clone()), timeout: None }) {
            Ok(_) => return Ok((target, lease)),
            Err(wgpu::PollError::Timeout) => continue,
            Err(error) => return Err(format!("waiting for the frame copy: {error}")),
        }
    }
}

/// Открывает общую текстуру кадра. Описатель остаётся у CEF.
unsafe fn open(
    device: &wgpu::Device,
    hal: &<Dx12 as wgpu::hal::Api>::Device,
    handle: HANDLE,
    size: wgpu::Extent3d,
    format: wgpu::TextureFormat,
    native: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT,
) -> Result<wgpu::Texture, String> {
    let mut resource: Option<ID3D12Resource> = None;
    unsafe { hal.raw_device().OpenSharedHandle(handle, &mut resource) }.map_err(|error| format!("OpenSharedHandle: {error}"))?;
    let resource = resource.ok_or("shared handle is not a D3D12 resource")?;
    // Кадр описывает другой процесс: копируем, только если ресурс ровно такой, как заявлено.
    let actual = unsafe { resource.GetDesc() };
    if actual.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
        || actual.Width != u64::from(size.width)
        || actual.Height != size.height
        || actual.DepthOrArraySize != 1
        || actual.MipLevels != 1
        || actual.SampleDesc.Count != 1
        || actual.SampleDesc.Quality != 0
        || actual.Format != native
    {
        return Err("shared texture does not match the frame description".to_owned());
    }
    let descriptor = wgpu::TextureDescriptor {
        label: Some("page frame (shared)"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    };
    // Общий ресурс D3D11 приходит и уходит в состоянии COMMON — у wgpu это PRESENT.
    Ok(unsafe {
        let texture = <Dx12 as wgpu::hal::Api>::Device::texture_from_raw(resource, format, descriptor.dimension, size, 1, 1);
        device.create_texture_from_hal::<Dx12>(texture, &descriptor, wgpu::TextureUses::PRESENT)
    })
}
