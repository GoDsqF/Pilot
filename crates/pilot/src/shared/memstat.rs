//! `PILOT_MEM_LOG=1`: память главного процесса по этапам — в журнал. Куча Rust считается
//! только в сборке с `--features memstat` (счётчик на каждое выделение).

#[cfg(feature = "memstat")]
mod counting {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

    pub static LIVE: AtomicUsize = AtomicUsize::new(0);
    pub static PEAK: AtomicUsize = AtomicUsize::new(0);

    pub struct Counting;

    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            let ptr = unsafe { System.alloc(layout) };
            if !ptr.is_null() {
                let live = LIVE.fetch_add(layout.size(), Relaxed) + layout.size();
                PEAK.fetch_max(live, Relaxed);
            }
            ptr
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            unsafe { System.dealloc(ptr, layout) };
            LIVE.fetch_sub(layout.size(), Relaxed);
        }
        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
            let new = unsafe { System.realloc(ptr, layout, new_size) };
            if !new.is_null() {
                LIVE.fetch_sub(layout.size(), Relaxed);
                let live = LIVE.fetch_add(new_size, Relaxed) + new_size;
                PEAK.fetch_max(live, Relaxed);
            }
            new
        }
    }

    #[global_allocator]
    static GLOBAL: Counting = Counting;
}

fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("PILOT_MEM_LOG").is_some())
}

const MB: f64 = 1024.0 * 1024.0;

/// Строка в журнал: этап, частная память процесса, куча Rust (если считается).
pub fn mark(stage: &str) {
    if !enabled() {
        return;
    }
    #[cfg(feature = "memstat")]
    let rust = format!(
        ", rust heap {:.1} MB (peak {:.1})",
        counting::LIVE.load(std::sync::atomic::Ordering::Relaxed) as f64 / MB,
        counting::PEAK.load(std::sync::atomic::Ordering::Relaxed) as f64 / MB
    );
    #[cfg(not(feature = "memstat"))]
    let rust = String::new();
    crate::log!("memory: {stage}: private {:.1} MB{rust}", private_bytes() as f64 / MB);
}

/// Через 2, 4 и 8 с после запуска; на 8-й — ещё и по выделениям (`regions`).
pub fn watch() {
    if !enabled() {
        return;
    }
    std::thread::spawn(|| {
        for (wait, at) in [(2, 2), (2, 4), (4, 8)] {
            std::thread::sleep(std::time::Duration::from_secs(wait));
            mark(&format!("{at} s"));
        }
        #[cfg(target_os = "windows")]
        win::regions("8 s");
    });
}

#[cfg(target_os = "windows")]
fn private_bytes() -> usize {
    use windows_sys::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut counters: PROCESS_MEMORY_COUNTERS_EX = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    let ok = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut counters as *mut _ as *mut PROCESS_MEMORY_COUNTERS, size) };
    if ok != 0 { counters.PrivateUsage } else { 0 }
}

#[cfg(not(target_os = "windows"))]
fn private_bytes() -> usize {
    0
}

#[cfg(target_os = "windows")]
mod win {
    use super::MB;
    use std::collections::HashMap;
    use windows_sys::Win32::System::Memory::{
        GetProcessHeaps, MEM_COMMIT, MEM_IMAGE, MEM_MAPPED, MEM_PRIVATE, MEMORY_BASIC_INFORMATION, VirtualQuery,
    };

    #[derive(Default)]
    struct Block {
        reserved: usize,
        committed: usize,
        regions: usize,
    }

    pub fn regions(stage: &str) {
        let mut heaps = vec![std::ptr::null_mut(); 256];
        let count = unsafe { GetProcessHeaps(heaps.len() as u32, heaps.as_mut_ptr()) } as usize;
        heaps.truncate(count.min(256));
        let heaps: Vec<usize> = heaps.iter().map(|heap| *heap as usize).collect();

        let mut blocks: HashMap<usize, Block> = HashMap::new();
        let (mut image, mut mapped) = (0usize, 0usize);
        let mut address = 0usize;
        loop {
            let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
            let got = unsafe { VirtualQuery(address as *const _, &mut info, std::mem::size_of::<MEMORY_BASIC_INFORMATION>()) };
            if got == 0 {
                break;
            }
            let base = info.AllocationBase as usize;
            if info.Type == MEM_PRIVATE && info.State != 0 && base != 0 {
                let block = blocks.entry(base).or_default();
                block.reserved += info.RegionSize;
                block.regions += 1;
                if info.State == MEM_COMMIT {
                    block.committed += info.RegionSize;
                }
            } else if info.State == MEM_COMMIT && info.Type == MEM_IMAGE {
                image += info.RegionSize;
            } else if info.State == MEM_COMMIT && info.Type == MEM_MAPPED {
                mapped += info.RegionSize;
            }
            address = info.BaseAddress as usize + info.RegionSize;
        }

        // Виды: кучи Windows (GetProcessHeaps), блоки по 2 МБ с выравниванием на 2 МБ
        // (суперстраницы PartitionAlloc Chromium), остальное — по размеру резерва.
        let mut kinds: HashMap<&str, (usize, usize)> = HashMap::new();
        let mut list: Vec<(usize, &Block, &str)> = Vec::new();
        for (base, block) in &blocks {
            let kind = if heaps.contains(base) {
                "heap"
            } else if block.reserved % (2 << 20) == 0 && base % (2 << 20) == 0 {
                "2mb-aligned"
            } else if block.reserved <= 1 << 20 {
                "small (<=1MB)"
            } else {
                "other"
            };
            let entry = kinds.entry(kind).or_default();
            entry.0 += block.committed;
            entry.1 += 1;
            list.push((*base, block, kind));
        }
        let total: usize = blocks.values().map(|block| block.committed).sum();
        crate::log!(
            "memory: {stage}: committed private {:.1} MB in {} blocks, image {:.1} MB, mapped {:.1} MB",
            total as f64 / MB,
            blocks.len(),
            image as f64 / MB,
            mapped as f64 / MB
        );
        let mut kinds: Vec<_> = kinds.into_iter().collect();
        kinds.sort_by(|a, b| b.1.0.cmp(&a.1.0));
        for (kind, (committed, count)) in kinds {
            crate::log!("memory:   {kind}: {:.1} MB in {count}", committed as f64 / MB);
        }
        list.sort_by(|a, b| b.1.committed.cmp(&a.1.committed));
        for (base, block, kind) in list.iter().take(25) {
            crate::log!(
                "memory:   {base:#x} {kind}: committed {:.1} MB of {:.1} MB, {} regions",
                block.committed as f64 / MB,
                block.reserved as f64 / MB,
                block.regions
            );
        }
    }
}
