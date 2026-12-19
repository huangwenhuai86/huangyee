//! Temporary allocation profiling for the +58MB memory-growth investigation.
//! Counts every heap allocation by size class and samples backtraces
//! (1 in 4096), logging periodic snapshots to a file so growth can be
//! attributed to call sites. Remove this module and the `#[global_allocator]`
//! hook in main.rs once the diagnosis is done.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::collections::HashMap;
use std::os::raw::c_void;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering};
use Ordering::Relaxed;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const SAMPLE_MASK: usize = 0xFFF; // sample 1 in 4096 allocations
const LOG_INTERVAL: Duration = Duration::from_secs(10);
const LOG_PATH: &str = r"D:\Documents\deepseek-harness\wisp\memlog.txt";
const NBUCKET: usize = 17; // 0: size 0, 1..=16: <=16 .. >256K

const BUCKET_LABELS: [&str; NBUCKET] = [
    "0", "<=16", "<=32", "<=64", "<=128", "<=256", "<=512", "<=1K", "<=2K", "<=4K", "<=8K",
    "<=16K", "<=32K", "<=64K", "<=128K", "<=256K", ">256K",
];

fn bucket(size: usize) -> usize {
    const T: [usize; 16] = [
        16, 32, 64, 128, 256, 512, 1024, 2048, 4096, 8192, 16384, 32768, 65536, 131072, 262144,
        usize::MAX,
    ];
    if size == 0 {
        return 0;
    }
    for (i, t) in T.iter().enumerate() {
        if size <= *t {
            return i + 1;
        }
    }
    NBUCKET - 1
}

static LIVE: AtomicIsize = AtomicIsize::new(0);
static TOTAL_ALLOCS: AtomicUsize = AtomicUsize::new(0);
static TOTAL_BYTES: AtomicUsize = AtomicUsize::new(0);
static SAMPLE_SEQ: AtomicUsize = AtomicUsize::new(0);
static BUCKET_LIVE: [AtomicUsize; NBUCKET] = [const { AtomicUsize::new(0) }; NBUCKET];
static BUCKET_ALLOC: [AtomicUsize; NBUCKET] = [const { AtomicUsize::new(0) }; NBUCKET];
static BUCKET_BYTES: [AtomicUsize; NBUCKET] = [const { AtomicUsize::new(0) }; NBUCKET];

// ---- Per-module attribution ----
// Allocations made while a thread carries a module tag accumulate under that
// module. The tag is thread-local: a free running on a different thread than
// its matching alloc is subtracted from the freeing thread's tag, so live
// counts are approximate across threads; churn (total allocated) is not.
pub mod tag {
    pub const APP: u8 = 0;
    pub const DOCK: u8 = 1;
    pub const COMMANDS: u8 = 2;
    pub const FILES: u8 = 3;
    pub const INDEXER: u8 = 4;
    pub const RENDER: u8 = 5;
    pub const TASKBAR: u8 = 6;
    pub const TRAY: u8 = 7;
}

const N_MODULES: usize = 8;
const MODULE_NAMES: [&str; N_MODULES] = [
    "app", "dock", "commands", "files", "indexer", "render", "taskbar", "tray",
];
static TAG_LIVE: [AtomicIsize; N_MODULES] = [const { AtomicIsize::new(0) }; N_MODULES];
static TAG_CHURN: [AtomicUsize; N_MODULES] = [const { AtomicUsize::new(0) }; N_MODULES];
static TAG_ALLOCS: [AtomicUsize; N_MODULES] = [const { AtomicUsize::new(0) }; N_MODULES];

thread_local! {
    static TAG: Cell<u8> = const { Cell::new(u8::MAX) };
}

/// Tag subsequent allocations on this thread with module `id` until changed.
pub fn set_tag(id: u8) {
    TAG.with(|t| t.set(id));
}

fn record_tag(size: usize, up: bool) {
    TAG.with(|t| {
        let id = t.get();
        if (id as usize) < N_MODULES {
            let i = id as usize;
            if up {
                TAG_LIVE[i].fetch_add(size as isize, Relaxed);
                TAG_CHURN[i].fetch_add(size, Relaxed);
                TAG_ALLOCS[i].fetch_add(1, Relaxed);
            } else {
                TAG_LIVE[i].fetch_sub(size as isize, Relaxed);
            }
        }
    });
}

// ---- Process-level memory, beyond the global-allocator hook ----
// The hook above only sees allocations through the Rust global allocator.
// D2D/DWrite/COM allocate on their own heaps, invisible there, so snapshots
// also report GetProcessMemoryInfo private usage plus a per-heap breakdown
// (GetProcessHeaps/HeapSummary), and estimated D2D surface bytes recorded at
// render-target/bitmap creation sites.

#[repr(C)]
struct ProcessMemoryCounters {
    cb: u32,
    page_fault_count: u32,
    peak_working_set_size: usize,
    working_set_size: usize,
    quota_peak_paged_pool_usage: usize,
    quota_paged_pool_usage: usize,
    quota_peak_non_paged_pool_usage: usize,
    quota_non_paged_pool_usage: usize,
    pagefile_usage: usize,
    peak_pagefile_usage: usize,
    private_usage: usize,
}

#[repr(C)]
struct HeapSummaryInfo {
    cb: u32,
    cb_allocated: usize,
    cb_committed: usize,
    cb_reserved: usize,
    cb_max_reserve: usize,
}

#[repr(C)]
struct MemoryBasicInformation64 {
    base_address: *mut c_void,
    allocation_base: *mut c_void,
    allocation_protect: u32,
    partition_id: u32,
    region_size: usize,
    state: u32,
    protect: u32,
    r#type: u32,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> *mut c_void;
    fn GetProcessHeap() -> *mut c_void;
    fn K32GetProcessMemoryInfo(
        process: *mut c_void,
        counters: *mut ProcessMemoryCounters,
        size: u32,
    ) -> i32;
    fn GetProcessHeaps(count: u32, list: *mut *mut c_void) -> u32;
    fn HeapSummary(heap: *mut c_void, flags: u32, summary: *mut HeapSummaryInfo) -> i32;
    fn VirtualQueryEx(
        process: *mut c_void,
        address: *mut c_void,
        info: *mut MemoryBasicInformation64,
        length: u32,
    ) -> usize;
    fn GetModuleHandleW(name: *const u16) -> *mut c_void;
    fn VirtualProtect(
        addr: *mut c_void,
        size: usize,
        new_protect: u32,
        old_protect: *mut u32,
    ) -> i32;
    fn GetProcAddress(module: *mut c_void, proc_name: *const u8) -> *mut c_void;
    fn CaptureStackBackTrace(
        frames_to_skip: u32,
        frames_to_capture: u32,
        trace: *mut *mut c_void,
        hash: *mut u32,
    ) -> u16;
}

fn process_memory() -> (usize, usize, usize) {
    unsafe {
        let mut c: ProcessMemoryCounters = std::mem::zeroed();
        c.cb = std::mem::size_of::<ProcessMemoryCounters>() as u32;
        if K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) != 0 {
            (c.private_usage, c.working_set_size, c.pagefile_usage)
        } else {
            (0, 0, 0)
        }
    }
}

fn heap_report() -> String {
    unsafe {
        let n = GetProcessHeaps(0, std::ptr::null_mut());
        if n == 0 {
            return String::new();
        }
        let mut handles: Vec<*mut c_void> = vec![std::ptr::null_mut(); n as usize];
        let got = GetProcessHeaps(n, handles.as_mut_ptr());
        if got == 0 {
            return String::new();
        }
        let count = (got as usize).min(n as usize);
        let proc_heap = GetProcessHeap();
        let mut total_alloc = 0usize;
        let mut total_committed = 0usize;
        let mut total_res = 0usize;
        let mut rows: Vec<(usize, usize, usize, *mut c_void)> = Vec::new();
        for h in handles.iter().take(count) {
            let h = *h;
            if h.is_null() {
                continue;
            }
            let mut s: HeapSummaryInfo = std::mem::zeroed();
            s.cb = std::mem::size_of::<HeapSummaryInfo>() as u32;
            if HeapSummary(h, 0, &mut s) != 0 {
                total_alloc += s.cb_allocated;
                total_committed += s.cb_committed;
                total_res += s.cb_reserved;
                rows.push((s.cb_allocated, s.cb_committed, s.cb_reserved, h));
            }
        }
        rows.sort_by(|a, b| b.0.cmp(&a.0));
        let mut out = format!(
            "HEAPS n={} alloc={} committed={} reserved={}\n",
            rows.len(),
            mib(total_alloc),
            mib(total_committed),
            mib(total_res)
        );
        for (i, (alloc, committed, res, h)) in rows.iter().enumerate() {
            let tag = if *h == proc_heap { " proc" } else { "" };
            out.push_str(&format!(
                "HEAP i={} h={:p}{} alloc={} committed={} reserved={}\n",
                i,
                h,
                tag,
                mib(*alloc),
                mib(*committed),
                mib(*res)
            ));
        }
        out
    }
}

fn vm_report() -> String {
    const MEM_COMMIT: u32 = 0x1000;
    const MEM_RESERVE: u32 = 0x2000;
    const MEM_PRIVATE: u32 = 0x20000;
    const MEM_MAPPED: u32 = 0x40000;
    const MEM_IMAGE: u32 = 0x100000;
    unsafe {
        let proc = GetCurrentProcess();
        let mut addr = 0usize;
        let mut priv_commit = 0usize;
        let mut priv_reserve = 0usize;
        let mut mapped_commit = 0usize;
        let mut image_commit = 0usize;
        let mut b: [(usize, usize); 4] = [(0, 0); 4];
        let mut tops: Vec<(usize, usize, u32)> = Vec::new();
        loop {
            let mut m: MemoryBasicInformation64 = std::mem::zeroed();
            let got = VirtualQueryEx(
                proc,
                addr as *mut c_void,
                &mut m,
                std::mem::size_of::<MemoryBasicInformation64>() as u32,
            );
            if got == 0 {
                break;
            }
            let sz = m.region_size;
            if sz == 0 {
                break;
            }
            if m.state == MEM_COMMIT {
                match m.r#type {
                    MEM_PRIVATE => {
                        priv_commit += sz;
                        let idx = if sz < 64 * 1024 {
                            0
                        } else if sz < 1024 * 1024 {
                            1
                        } else if sz < 16 * 1024 * 1024 {
                            2
                        } else {
                            3
                        };
                        b[idx].0 += 1;
                        b[idx].1 += sz;
                        tops.push((sz, m.base_address as usize, m.protect));
                    }
                    MEM_MAPPED => mapped_commit += sz,
                    MEM_IMAGE => image_commit += sz,
                    _ => {}
                }
            } else if m.state == MEM_RESERVE && m.r#type == MEM_PRIVATE {
                priv_reserve += sz;
            }
            addr = (m.base_address as usize) + sz;
            if addr >= 0x0000_7FFF_FFFF_FFF0 {
                break;
            }
        }
        tops.sort_by(|a, b| b.0.cmp(&a.0));
        let labels = ["lt64K", "64K-1M", "1M-16M", "ge16M"];
        let mut out = format!(
            "VM private_commit={} private_reserve={} mapped_commit={} image_commit={}\n",
            mib(priv_commit),
            mib(priv_reserve),
            mib(mapped_commit),
            mib(image_commit)
        );
        for (i, (n, bytes)) in b.iter().enumerate() {
            out.push_str(&format!(
                "VM SIZE {} n={} b={}\n",
                labels[i],
                n,
                mib(*bytes)
            ));
        }
        for (sz, base, prot) in tops.iter().take(5) {
            out.push_str(&format!(
                "VM TOP base={:p} size={} protect={:#x}\n",
                *base as *mut c_void,
                mib(*sz),
                prot
            ));
        }
        out
    }
}

static SURF_RT: AtomicIsize = AtomicIsize::new(0);
static SURF_RT_N: AtomicUsize = AtomicUsize::new(0);
static SURF_BMP_CHURN: AtomicUsize = AtomicUsize::new(0);
static SURF_BMP_N: AtomicUsize = AtomicUsize::new(0);

/// A render-target surface of `w`x`h` BGRA pixels was created.
pub fn note_render_target(w: u32, h: u32) {
    SURF_RT.fetch_add(((w as usize) * (h as usize) * 4) as isize, Relaxed);
    SURF_RT_N.fetch_add(1, Relaxed);
}

/// A render target resized from old to new pixel dimensions.
pub fn note_rt_resize(ow: u32, oh: u32, nw: u32, nh: u32) {
    let delta = ((nw as usize) * (nh as usize) - (ow as usize) * (oh as usize)) * 4;
    SURF_RT.fetch_add(delta as isize, Relaxed);
}

/// A D2D bitmap of `w`x`h` pixels was created (churn only; caches drop later).
pub fn note_bitmap(w: u32, h: u32) {
    SURF_BMP_CHURN.fetch_add((w as usize) * (h as usize) * 4, Relaxed);
    SURF_BMP_N.fetch_add(1, Relaxed);
}

#[derive(Default, Clone, Copy)]
struct Stats {
    count: u64,
    bytes: u64,
}

static BT_STORE: OnceLock<Mutex<HashMap<String, Stats>>> = OnceLock::new();
fn bt_store() -> &'static Mutex<HashMap<String, Stats>> {
    BT_STORE.get_or_init(|| Mutex::new(HashMap::new()))
}

thread_local! {
    static CAPTURING: Cell<bool> = const { Cell::new(false) };
}

pub struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        unsafe {
            let ptr = System.alloc(layout);
            if !ptr.is_null() {
                record(layout.size(), true);
                maybe_sample(layout.size());
            }
            ptr
        }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe {
            record(layout.size(), false);
            System.dealloc(ptr, layout);
        }
    }
}

fn record(size: usize, up: bool) {
    let b = bucket(size);
    if up {
        TOTAL_ALLOCS.fetch_add(1, Relaxed);
        TOTAL_BYTES.fetch_add(size, Relaxed);
        BUCKET_LIVE[b].fetch_add(size, Relaxed);
        BUCKET_ALLOC[b].fetch_add(1, Relaxed);
        BUCKET_BYTES[b].fetch_add(size, Relaxed);
        LIVE.fetch_add(size as isize, Relaxed);
    } else {
        BUCKET_LIVE[b].fetch_sub(size, Relaxed);
        LIVE.fetch_sub(size as isize, Relaxed);
    }
    record_tag(size, up);
}

fn maybe_sample(size: usize) {
    if CAPTURING.with(|c| c.get()) {
        return;
    }
    // Inside the IAT attribution hooks this thread already holds RANGES;
    // grabbing BT_STORE here could ring with a thread that holds BT_STORE
    // and (via a nested allocation) reaches for RANGES. Skip sampling on
    // the hook path.
    if IN_HOOK.with(|c| c.get()) {
        return;
    }
    let n = SAMPLE_SEQ.fetch_add(1, Relaxed);
    if n & SAMPLE_MASK != 0 {
        return;
    }
    // CAPTURING spans the entire sample build (capture, key, locked
    // insert) so nested allocations never re-enter sampling.
    CAPTURING.with(|c| c.set(true));
    let text = std::backtrace::Backtrace::force_capture().to_string();
    let key = make_key(&text);
    if key.is_empty() {
        CAPTURING.with(|c| c.set(false));
        return;
    }
    // Suspend hook attribution for the locked insert: HashMap growth here
    // allocates through our own HeapAlloc trampoline, which would otherwise
    // run attr_from_stack (re-grabbing RANGES) while we hold BT_STORE.
    IN_HOOK.with(|c| c.set(true));
    let mut map = bt_store().lock().unwrap_or_else(|e| e.into_inner());
    let entry = map.entry(key).or_insert(Stats { count: 0, bytes: 0 });
    entry.count += 1;
    entry.bytes += size as u64;
    drop(map);
    IN_HOOK.with(|c| c.set(false));
    CAPTURING.with(|c| c.set(false));
}

/// Extract the first few meaningful frames (skipping allocator/std internals)
/// from a std::backtrace rendering, as "file.rs:line<-file.rs:line<-..." keys.
fn make_key(text: &str) -> String {
    const SKIP_SUBSTR: [&str; 6] = [
        "memlog", "alloc::alloc", "core::ptr", "std::sys", "__", "backtrace",
    ];
    let mut out: Vec<String> = Vec::new();
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let trimmed = line.trim_start();
        let digits: String = trimmed.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() {
            continue;
        }
        let rest = trimmed[digits.len()..].trim_start();
        if !rest.starts_with(':') {
            continue;
        }
        let symbol = rest[1..].trim();
        let mut location = String::new();
        if let Some(next) = lines.next() {
            let next_trimmed = next.trim();
            if let Some(after) = next_trimmed.strip_prefix("at ") {
                location = after.trim().to_string();
            }
        }
        if SKIP_SUBSTR.iter().any(|s| symbol.contains(s) || location.contains(s)) {
            continue;
        }
        if symbol.starts_with("alloc::") || symbol.starts_with("core::") || symbol.starts_with('<')
        {
            continue;
        }
        let item = if location.is_empty() {
            symbol.chars().take(48).collect()
        } else {
            let parts: Vec<&str> = location.split(['/', '\\']).collect();
            let start = parts.len().saturating_sub(2);
            format!("{}/{}", parts[start..].join("/"), last_colon_field(&location))
        };
        out.push(item);
        if out.len() >= 5 {
            break;
        }
    }
    out.join("<-")
}

fn last_colon_field(loc: &str) -> String {
    match loc.rfind(':') {
        Some(i) => loc[i + 1..].to_string(),
        None => String::new(),
    }
}

fn mib(bytes: usize) -> String {
    format!("{:.1}MiB", bytes as f64 / 1_048_576.0)
}

/// Start the background logger. Call once from main().
pub fn start() {
    std::panic::set_hook(Box::new(|info| {
        use std::io::Write;
        let path = std::path::Path::new(r"D:\Documents\deepseek-harness\wisp\panic.txt");
        let _ = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .and_then(|mut f| writeln!(f, "[pid={}] {}", std::process::id(), info));
    }));
    let header = format!(
        "=== memlog start pid={} t=0 exe={} ===\n",
        std::process::id(),
        std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default()
    );
    let _ = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(LOG_PATH)
        .and_then(|mut f| {
            use std::io::Write;
            f.write_all(header.as_bytes())
        });
    std::thread::Builder::new()
        .name("memlog".into())
        .spawn(|| {
            attr_tick();
            let boot = Instant::now();
            let mut prev_live = 0isize;
            let mut prev_map: HashMap<String, Stats> = HashMap::new();
            let mut file = match std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(LOG_PATH)
            {
                Ok(f) => f,
                Err(_) => return,
            };
            loop {
                std::thread::sleep(LOG_INTERVAL);
                snapshot(&mut file, &mut prev_live, &mut prev_map, boot.elapsed());
            }
        })
        .ok();
}

fn snapshot(file: &mut std::fs::File, prev_live: &mut isize, prev_map: &mut HashMap<String, Stats>, elapsed: Duration) {
    use std::io::Write;
    let live = LIVE.load(Relaxed);
    let allocs = TOTAL_ALLOCS.load(Relaxed);
    let churn = TOTAL_BYTES.load(Relaxed);
    let map = bt_store().lock().unwrap_or_else(|e| e.into_inner());
    let mut rows: Vec<(String, Stats)> = map.iter().map(|(k, v)| (k.clone(), *v)).collect();
    drop(map);
    // Top by current sampled bytes.
    rows.sort_by(|a, b| b.1.bytes.cmp(&a.1.bytes));
    // Growth deltas vs previous snapshot.
    let mut deltas: Vec<(String, i64)> = rows
        .iter()
        .map(|(k, v)| {
            let before = prev_map.get(k).map(|s| s.bytes as i64).unwrap_or(0);
            (k.clone(), v.bytes as i64 - before)
        })
        .filter(|(_, d)| *d > 0)
        .collect();
    deltas.sort_by(|a, b| b.1.cmp(&a.1));
    *prev_map = rows.iter().map(|(k, v)| (k.clone(), *v)).collect();
    let live_delta = (live - *prev_live).max(0) as usize;
    *prev_live = live;

    let mut buckets: Vec<(usize, usize, usize)> = (1..NBUCKET)
        .map(|i| {
            (
                i,
                BUCKET_LIVE[i].load(Relaxed),
                BUCKET_ALLOC[i].load(Relaxed),
            )
        })
        .filter(|(_, live, _)| *live > 0)
        .collect();
    buckets.sort_by(|a, b| b.1.cmp(&a.1));

    let mut buf = String::new();
    buf.push_str(&format!(
        "\n=== t={:.0}s pid={} live={} live_delta={} allocs={} churn={} ===\n",
        elapsed.as_secs(),
        std::process::id(),
        mib(live.max(0) as usize),
        mib(live_delta),
        allocs,
        mib(churn),
    ));
    let (private, ws, pagefile) = process_memory();
    buf.push_str(&format!(
        "PROC private={} ws={} pagefile={}\n",
        mib(private),
        mib(ws),
        mib(pagefile)
    ));
    buf.push_str(&heap_report());
    buf.push_str(&vm_report());
    attr_tick();
    buf.push_str(&attr_report());
    // Format-region allocations are memlog-internal: suspend hook
    // attribution so the snapshot never blocks on RANGES.
    IN_HOOK.with(|c| c.set(true));
    buf.push_str(&format!(
        "D2D rt_live={} rt_n={} bmp_churn={} bmp_n={}\n",
        mib(SURF_RT.load(Relaxed).max(0) as usize),
        SURF_RT_N.load(Relaxed),
        mib(SURF_BMP_CHURN.load(Relaxed)),
        SURF_BMP_N.load(Relaxed),
    ));
    for (i, live_b, n) in buckets.iter().take(6) {
        buf.push_str(&format!(
            "BUCKET {} live={} n={}\n",
            BUCKET_LABELS[*i],
            mib(*live_b),
            n
        ));
    }
    for (i, name) in MODULE_NAMES.iter().enumerate() {
        let live = TAG_LIVE[i].load(Relaxed);
        let churn = TAG_CHURN[i].load(Relaxed);
        if live > 0 || churn > 0 {
            buf.push_str(&format!(
                "MODULE {} live={} churn={} allocs={}\n",
                name,
                mib(live.max(0) as usize),
                mib(churn),
                TAG_ALLOCS[i].load(Relaxed)
            ));
        }
    }
    for (key, stats) in rows.iter().take(10) {
        if stats.bytes == 0 {
            continue;
        }
        buf.push_str(&format!(
            "TOP-LIVE {} {} n={}\n",
            key,
            mib(stats.bytes as usize),
            stats.count
        ));
    }
    for (key, delta) in deltas.iter().take(8) {
        buf.push_str(&format!("GROWTH {} +{}\n", key, mib(*delta as usize)));
    }
    IN_HOOK.with(|c| c.set(false));
    let _ = file.write_all(buf.as_bytes());
    let _ = file.flush();
}
// ---- IAT attribution: which module owns the process-heap allocations? ----
// D2D/DWrite/COM/CRT allocate through their import tables, invisible to the
// global-allocator hook above. Patching the IAT slots for HeapAlloc /
// HeapReAlloc / HeapFree, the Rtl* equivalents, CoTaskMem* and
// GlobalAlloc/GlobalFree lets every process-heap allocation be attributed
// to the importing module (stack-walk the caller). msvcrt.dll is hooked as
// a legacy-CRT pass-through (like ucrtbase) so old-style modules such as
// d2d1 that allocate via msvcrt!malloc are attributed to their caller.
// A ptr -> (size | idx<<40) table tracks frees so per-module
// live bytes can be reported. Measurement-only overhead.

const NA: usize = 32;
const ATTR_MODULES: [&str; NA] = [
    "d2d1.dll",
    "dwrite.dll",
    "combase.dll",
    "ole32.dll",
    "ucrtbase.dll",
    "gdi32.dll",
    "user32.dll",
    "dwmapi.dll",
    "dxgi.dll",
    "d3d11.dll",
    "msvcrt.dll",
    // batch 11: shell / file-search / OLE DB stack. The no-index variant
    // parks ~65MiB on the process heap that the modules above never see:
    // file search (shell32 SHCreateItemFromParsingName / PrivateExtract-
    // IconsW, Windows.Storage image factory, WIC, propsys, thumbcache)
    // allocates there. UCRT_IDX/MSCRVT_IDX and the exe/other tail stay
    // valid: new names are inserted after msvcrt.
    "shell32.dll",
    "kernelbase.dll",
    "windows.storage.dll",
    "WindowsCodecs.dll",
    "thumbcache.dll",
    "propsys.dll",
    "shcore.dll",
    "wintypes.dll",
    "gdi32full.dll",
    "msctf.dll",
    "textinputframework.dll",
    "CoreUIComponents.dll",
    "oledb32.dll",
    "tquery.dll",
    "mssitelib.dll",
    // batch 13: focus-time injected modules, confirmed by the ab22 cdb
    // big-alloc capture: Chatterfly TSF/PY IME own ~80% of >=16KiB heap
    // allocations during the display phase; uiautomationcore and
    // voice_input load in the same wave. attr_tick() hooks them on load.
    "ChatterflyPY.ime",
    "ChatterflyTSF.ime",
    "uiautomationcore.dll",
    "voice_input_bundle64.dll",
    "huangyee.exe",
    "other",
];
const OTHER: usize = NA - 1;
const EXE_IDX: usize = NA - 2;
// ucrtbase is a pass-through: almost every module allocates via the CRT, so
// a ucrtbase frame on the stack must not win attribution — keep scanning to
// the real caller (the frame above the CRT).
const UCRT_IDX: usize = 4;
// msvcrt.dll is the legacy-CRT pass-through (same semantics as ucrtbase):
// d2d1 and other old-style modules allocate via msvcrt!malloc, so an msvcrt
// frame must not win attribution - keep scanning to the real caller.
const MSCRVT_IDX: usize = 10;
const TRACE_MIN: usize = 16; // allocations below this are counted but not tabled

type AllocFn = unsafe extern "system" fn(*mut c_void, u32, usize) -> *mut c_void;
type ReallocFn = unsafe extern "system" fn(*mut c_void, u32, *mut c_void, usize) -> *mut c_void;
type FreeFn = unsafe extern "system" fn(*mut c_void, u32, *mut c_void) -> i32;
type ComAllocFn = unsafe extern "system" fn(usize) -> *mut c_void;
type ComReallocFn = unsafe extern "system" fn(*mut c_void, usize) -> *mut c_void;
type ComFreeFn = unsafe extern "system" fn(*mut c_void);
type GlobAllocFn = unsafe extern "system" fn(u32, usize) -> *mut c_void;
type GlobFreeFn = unsafe extern "system" fn(*mut c_void) -> *mut c_void;

static A_ALLOC_N: [AtomicUsize; NA] = [const { AtomicUsize::new(0) }; NA];
static A_ALLOC_B: [AtomicUsize; NA] = [const { AtomicUsize::new(0) }; NA];
static A_FREE_N: [AtomicUsize; NA] = [const { AtomicUsize::new(0) }; NA];
static A_FREE_B: [AtomicUsize; NA] = [const { AtomicUsize::new(0) }; NA];
static A_PREV_B: [AtomicUsize; NA] = [const { AtomicUsize::new(0) }; NA];
static HOOK_SCANNED: [AtomicBool; NA] = [const { AtomicBool::new(false) }; NA];
static HOOK_SLOTS: [AtomicUsize; NA] = [const { AtomicUsize::new(0) }; NA];

static ORIG_ALLOC: AtomicUsize = AtomicUsize::new(0);
static ORIG_REALLOC: AtomicUsize = AtomicUsize::new(0);
static ORIG_FREE: AtomicUsize = AtomicUsize::new(0);
static ORIG_COM_ALLOC: AtomicUsize = AtomicUsize::new(0);
static ORIG_COM_REALLOC: AtomicUsize = AtomicUsize::new(0);
static ORIG_COM_FREE: AtomicUsize = AtomicUsize::new(0);
static ORIG_GLOB_ALLOC: AtomicUsize = AtomicUsize::new(0);
static ORIG_GLOB_FREE: AtomicUsize = AtomicUsize::new(0);

static PROC_HEAP: AtomicUsize = AtomicUsize::new(0);
thread_local! { static IN_HOOK: Cell<bool> = const { Cell::new(false) }; }

// Open-addressing ptr -> (size | idx << 40); 0 = empty, 1 = tombstone.
const TSIZE: usize = 1 << 17;
const TMASK: usize = TSIZE - 1;
static T_KEY: [AtomicUsize; TSIZE] = [const { AtomicUsize::new(0) }; TSIZE];
static T_VAL: [AtomicUsize; TSIZE] = [const { AtomicUsize::new(0) }; TSIZE];
static T_LOCK: AtomicBool = AtomicBool::new(false);
static T_OVER: AtomicUsize = AtomicUsize::new(0);

// (start, end, idx) of hooked modules, rebuilt by the memlog thread.
static RANGES: Mutex<Vec<(usize, usize, usize)>> = Mutex::new(Vec::new());

fn proc_heap() -> usize {
    let h = PROC_HEAP.load(Relaxed);
    if h != 0 {
        return h;
    }
    let h = unsafe { GetProcessHeap() } as usize;
    PROC_HEAP.store(h, Relaxed);
    h
}

fn t_lock() -> bool {
    let mut spins = 0u32;
    loop {
        if T_LOCK
            .compare_exchange(false, true, Ordering::Acquire, Relaxed)
            .is_ok()
        {
            return true;
        }
        std::hint::spin_loop();
        spins += 1;
        if spins > 200_000 {
            return false;
        }
    }
}

unsafe fn t_insert(ptr: usize, size: usize, idx: usize) {
    if !t_lock() {
        T_OVER.fetch_add(1, Relaxed);
        return;
    }
    let mut i = (ptr.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 47) as usize;
    for _ in 0..TSIZE {
        let k = T_KEY[i].load(Relaxed);
        if k == 0 || k == 1 {
            T_KEY[i].store(ptr, Relaxed);
            T_VAL[i].store(size | (idx << 40), Relaxed);
            break;
        }
        if k == ptr {
            T_VAL[i].store(size | (idx << 40), Relaxed);
            break;
        }
        i = (i + 1) & TMASK;
    }
    T_LOCK.store(false, Ordering::Release);
}

unsafe fn t_remove(ptr: usize) -> Option<(usize, usize)> {
    if !t_lock() {
        T_OVER.fetch_add(1, Relaxed);
        return None;
    }
    let mut i = (ptr.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 47) as usize;
    let mut out = None;
    for _ in 0..TSIZE {
        let k = T_KEY[i].load(Relaxed);
        if k == 0 {
            break;
        }
        if k == ptr {
            let v = T_VAL[i].swap(0, Relaxed);
            T_KEY[i].store(1, Relaxed); // tombstone keeps probe chains valid
            out = Some((v & ((1usize << 40) - 1), v >> 40));
            break;
        }
        i = (i + 1) & TMASK;
    }
    T_LOCK.store(false, Ordering::Release);
    out
}

static CSTBT: AtomicUsize = AtomicUsize::new(0);

// Resolved at runtime: the linker resolves __imp_CaptureStackBackTrace
// unreliably against this SDK's kernel32.lib, so fetch the address directly.
unsafe fn capture_stack_back_trace(
    skip: u32,
    cap: u32,
    trace: *mut *mut c_void,
    hash: *mut u32,
) -> u16 {
    type F = unsafe extern "system" fn(u32, u32, *mut *mut c_void, *mut u32) -> u16;
    let mut p = CSTBT.load(Relaxed);
    if p == 0 {
        // This system's kernel32.dll does not export CaptureStackBackTrace
        // (GetProcAddress -> 127); ntdll.dll exports the identical-signature
        // RtlCaptureStackBackTrace, so resolve against ntdll instead.
        let name = b"RtlCaptureStackBackTrace\0";
        let kh: Vec<u16> = "ntdll.dll\0".encode_utf16().collect();
        let khm = GetModuleHandleW(kh.as_ptr());
        p = GetProcAddress(khm, name.as_ptr()) as usize;
        if p == 0 {
            return 0;
        }
        CSTBT.store(p, Relaxed);
    }
    std::mem::transmute::<usize, F>(p)(skip, cap, trace, hash)
}

unsafe fn attr_from_stack() -> usize {
    // The trampoline adds wrapper frames (ntdll RtlCaptureStackBackTrace),
    // so scan several frames and take the first one landing inside a hooked
    // module — skipping ucrtbase frames, which are pass-through: the caller
    // that went through the CRT owns the allocation. Our own trampoline
    // frames (exe) only seed the fallback: a deeper caller frame always
    // wins, so Rust-std allocations (all-exe stacks) fall back to the exe
    // bucket instead of stealing module attribs.
    let mut buf: [*mut c_void; 8] = [std::ptr::null_mut(); 8];
    let n = capture_stack_back_trace(1, 8, buf.as_mut_ptr(), std::ptr::null_mut());
    if n == 0 {
        return OTHER;
    }
    let ranges = RANGES.lock().unwrap_or_else(|e| e.into_inner());
    let mut fallback = OTHER;
    for f in 0..n as usize {
        let addr = buf[f] as usize;
        if addr == 0 {
            continue;
        }
        let mut matched = OTHER;
        for &(s, e, i) in ranges.iter() {
            if addr >= s && addr < e {
                matched = i;
                break;
            }
        }
        if matched != OTHER {
            if matched == EXE_IDX {
                if fallback == OTHER {
                    fallback = EXE_IDX;
                }
            } else if matched != UCRT_IDX && matched != MSCRVT_IDX {
                return matched;
            }
        }
    }
    fallback
}

unsafe fn orig_alloc(heap: *mut c_void, flags: u32, size: usize) -> *mut c_void {
    let f: AllocFn = std::mem::transmute(ORIG_ALLOC.load(Relaxed));
    f(heap, flags, size)
}
unsafe fn orig_realloc(
    heap: *mut c_void,
    flags: u32,
    ptr: *mut c_void,
    size: usize,
) -> *mut c_void {
    let f: ReallocFn = std::mem::transmute(ORIG_REALLOC.load(Relaxed));
    f(heap, flags, ptr, size)
}
unsafe fn orig_free(heap: *mut c_void, flags: u32, ptr: *mut c_void) -> i32 {
    let f: FreeFn = std::mem::transmute(ORIG_FREE.load(Relaxed));
    f(heap, flags, ptr)
}
unsafe fn orig_com_alloc(size: usize) -> *mut c_void {
    let f: ComAllocFn = std::mem::transmute(ORIG_COM_ALLOC.load(Relaxed));
    f(size)
}
unsafe fn orig_com_realloc(ptr: *mut c_void, size: usize) -> *mut c_void {
    let f: ComReallocFn = std::mem::transmute(ORIG_COM_REALLOC.load(Relaxed));
    f(ptr, size)
}
unsafe fn orig_com_free(ptr: *mut c_void) {
    let f: ComFreeFn = std::mem::transmute(ORIG_COM_FREE.load(Relaxed));
    f(ptr)
}

unsafe fn orig_glob_alloc(flags: u32, size: usize) -> *mut c_void {
    let f: GlobAllocFn = std::mem::transmute(ORIG_GLOB_ALLOC.load(Relaxed));
    f(flags, size)
}

unsafe fn orig_glob_free(ptr: *mut c_void) -> *mut c_void {
    let f: GlobFreeFn = std::mem::transmute(ORIG_GLOB_FREE.load(Relaxed));
    f(ptr)
}

unsafe extern "system" fn attr_heap_alloc(heap: *mut c_void, flags: u32, size: usize) -> *mut c_void {
    if IN_HOOK.with(|c| c.get()) {
        return orig_alloc(heap, flags, size);
    }
    IN_HOOK.with(|c| c.set(true));
    let p = orig_alloc(heap, flags, size);
    // Track ALL heaps: msvcrt.dll's CRT heap is HeapCreate'd (handle !=
    // GetProcessHeap), so the d2d1 -> msvcrt malloc -> HeapAlloc path would
    // stay invisible under the old proc_heap()-only filter (batch 10).
    if !p.is_null() {
        let idx = attr_from_stack();
        A_ALLOC_N[idx].fetch_add(1, Relaxed);
        A_ALLOC_B[idx].fetch_add(size, Relaxed);
        if size >= TRACE_MIN {
            t_insert(p as usize, size, idx);
        }
    }
    IN_HOOK.with(|c| c.set(false));
    p
}

unsafe extern "system" fn attr_heap_free(heap: *mut c_void, flags: u32, ptr: *mut c_void) -> i32 {
    if IN_HOOK.with(|c| c.get()) {
        return orig_free(heap, flags, ptr);
    }
    if !ptr.is_null() {
        if let Some((size, idx)) = t_remove(ptr as usize) {
            A_FREE_N[idx].fetch_add(1, Relaxed);
            A_FREE_B[idx].fetch_add(size, Relaxed);
        }
    }
    orig_free(heap, flags, ptr)
}

unsafe extern "system" fn attr_heap_realloc(
    heap: *mut c_void,
    flags: u32,
    ptr: *mut c_void,
    size: usize,
) -> *mut c_void {
    if IN_HOOK.with(|c| c.get()) {
        return orig_realloc(heap, flags, ptr, size);
    }
    IN_HOOK.with(|c| c.set(true));
    let mut idx = OTHER;
    if !ptr.is_null() {
        if let Some((osize, oidx)) = t_remove(ptr as usize) {
            A_FREE_N[oidx].fetch_add(1, Relaxed);
            A_FREE_B[oidx].fetch_add(osize, Relaxed);
            idx = oidx;
        }
    }
    let p = orig_realloc(heap, flags, ptr, size);
    if !p.is_null() {
        if idx == OTHER {
            idx = attr_from_stack();
        }
        A_ALLOC_N[idx].fetch_add(1, Relaxed);
        A_ALLOC_B[idx].fetch_add(size, Relaxed);
        if size >= TRACE_MIN {
            t_insert(p as usize, size, idx);
        }
    }
    IN_HOOK.with(|c| c.set(false));
    p
}

unsafe extern "system" fn attr_com_alloc(size: usize) -> *mut c_void {
    if IN_HOOK.with(|c| c.get()) {
        return orig_com_alloc(size);
    }
    IN_HOOK.with(|c| c.set(true));
    let p = orig_com_alloc(size);
    if !p.is_null() {
        let idx = attr_from_stack();
        A_ALLOC_N[idx].fetch_add(1, Relaxed);
        A_ALLOC_B[idx].fetch_add(size, Relaxed);
        if size >= TRACE_MIN {
            t_insert(p as usize, size, idx);
        }
    }
    IN_HOOK.with(|c| c.set(false));
    p
}

unsafe extern "system" fn attr_com_free(ptr: *mut c_void) {
    if IN_HOOK.with(|c| c.get()) {
        return orig_com_free(ptr);
    }
    if !ptr.is_null() {
        if let Some((size, idx)) = t_remove(ptr as usize) {
            A_FREE_N[idx].fetch_add(1, Relaxed);
            A_FREE_B[idx].fetch_add(size, Relaxed);
        }
    }
    orig_com_free(ptr)
}

unsafe extern "system" fn attr_com_realloc(ptr: *mut c_void, size: usize) -> *mut c_void {
    if IN_HOOK.with(|c| c.get()) {
        return orig_com_realloc(ptr, size);
    }
    IN_HOOK.with(|c| c.set(true));
    let mut idx = OTHER;
    if !ptr.is_null() {
        if let Some((osize, oidx)) = t_remove(ptr as usize) {
            A_FREE_N[oidx].fetch_add(1, Relaxed);
            A_FREE_B[oidx].fetch_add(osize, Relaxed);
            idx = oidx;
        }
    }
    let p = orig_com_realloc(ptr, size);
    if !p.is_null() {
        if idx == OTHER {
            idx = attr_from_stack();
        }
        A_ALLOC_N[idx].fetch_add(1, Relaxed);
        A_ALLOC_B[idx].fetch_add(size, Relaxed);
        if size >= TRACE_MIN {
            t_insert(p as usize, size, idx);
        }
    }
    IN_HOOK.with(|c| c.set(false));
    p
}

// GlobalAlloc/GlobalFree: legacy heap API (d2d1/user32 import tables).
// GlobalAlloc is process-heap backed; track it like HeapAlloc. GlobalFree
// returns HGLOBAL (not BOOL), so its trampoline keeps the pointer return.
unsafe extern "system" fn attr_glob_alloc(flags: u32, size: usize) -> *mut c_void {
    if IN_HOOK.with(|c| c.get()) {
        return orig_glob_alloc(flags, size);
    }
    IN_HOOK.with(|c| c.set(true));
    let p = orig_glob_alloc(flags, size);
    if !p.is_null() {
        let idx = attr_from_stack();
        A_ALLOC_N[idx].fetch_add(1, Relaxed);
        A_ALLOC_B[idx].fetch_add(size, Relaxed);
        if size >= TRACE_MIN {
            t_insert(p as usize, size, idx);
        }
    }
    IN_HOOK.with(|c| c.set(false));
    p
}

unsafe extern "system" fn attr_glob_free(ptr: *mut c_void) -> *mut c_void {
    if IN_HOOK.with(|c| c.get()) {
        return orig_glob_free(ptr);
    }
    if !ptr.is_null() {
        if let Some((size, idx)) = t_remove(ptr as usize) {
            A_FREE_N[idx].fetch_add(1, Relaxed);
            A_FREE_B[idx].fetch_add(size, Relaxed);
        }
    }
    orig_glob_free(ptr)
}

// ---- IAT patching ----

#[repr(C)]
struct ImportDesc {
    original_first_thunk: u32,
    time_date_stamp: u32,
    forwarder_chain: u32,
    name: u32,
    first_thunk: u32,
}

unsafe fn cstr_at(p: *const u8, max: usize) -> String {
    let mut n = 0;
    while n < max && *p.add(n) != 0 {
        n += 1;
    }
    String::from_utf8_lossy(std::slice::from_raw_parts(p, n)).into_owned()
}

unsafe fn patch_iat_slot(slot: *mut usize, tramp: usize) {
    let page = (slot as usize) & !0xFFF;
    let mut old = 0u32;
    let ok = VirtualProtect(page as *mut c_void, 0x2000, 0x04, &mut old);
    *slot = tramp;
    if ok != 0 {
        let mut dummy = 0u32;
        VirtualProtect(page as *mut c_void, 0x2000, old, &mut dummy);
    }
}

unsafe fn attr_hook_module(base: *mut c_void, idx: usize) -> usize {
    let mut patched = 0usize;
    let dos = base as *const u8;
    let lfanew = *(dos.add(0x3C) as *const i32);
    let nt = dos.add(lfanew as usize);
    if *(nt as *const u32) != 0x0000_4550 {
        return 0;
    }
    let opt = nt.add(24);
    let magic = *(opt as *const u16);
    let dd = if magic == 0x020B { opt.add(112) } else { opt.add(96) };
    let imp_rva = *(dd.add(8) as *const u32); // import table = data dir index 1
    if imp_rva == 0 {
        return 0;
    }
    let mut d = (base as *const u8).add(imp_rva as usize) as *const ImportDesc;
    loop {
        if (*d).name == 0 && (*d).first_thunk == 0 {
            break;
        }
        if (*d).name != 0 && (*d).first_thunk != 0 {
            // Dispatch by function name only: the provider dll name in the
            // import descriptor is an api-set alias (api-ms-win-core-heap-*)
            // for most system modules, so provider names cannot be trusted.
            {
                let thunk_rva = if (*d).original_first_thunk != 0 {
                    (*d).original_first_thunk
                } else {
                    (*d).first_thunk
                };
                let mut i = 0usize;
                loop {
                    let tv = *(((base as *const u8).add(thunk_rva as usize + i * 8)) as *const usize);
                    if tv == 0 {
                        break;
                    }
                    if tv & 0x8000_0000 != 0 {
                        i += 1; // ordinal import
                        continue;
                    }
                    let fname =
                        cstr_at((base as *const u8).add((tv & 0x7FFF_FFFF) as usize + 2), 32);
                    let slot = ((base as *mut u8).add((*d).first_thunk as usize + i * 8)) as *mut usize;
                    let cur = *slot;
                    if cur != 0 {
                        let hit: Option<(&'static AtomicUsize, usize)> = {
                            match fname.as_str() {
                                "HeapAlloc" => Some((
                                    &ORIG_ALLOC,
                                    {
                                        let g: AllocFn = attr_heap_alloc;
                                        g as usize
                                    },
                                )),
                                "HeapReAlloc" => Some((
                                    &ORIG_REALLOC,
                                    {
                                        let g: ReallocFn = attr_heap_realloc;
                                        g as usize
                                    },
                                )),
                                "HeapFree" => Some((
                                    &ORIG_FREE,
                                    {
                                        let g: FreeFn = attr_heap_free;
                                        g as usize
                                    },
                                )),
                                "RtlAllocateHeap" => Some((
                                    &ORIG_ALLOC,
                                    {
                                        let g: AllocFn = attr_heap_alloc;
                                        g as usize
                                    },
                                )),
                                "RtlReAllocateHeap" => Some((
                                    &ORIG_REALLOC,
                                    {
                                        let g: ReallocFn = attr_heap_realloc;
                                        g as usize
                                    },
                                )),
                                "RtlFreeHeap" => Some((
                                    &ORIG_FREE,
                                    {
                                        let g: FreeFn = attr_heap_free;
                                        g as usize
                                    },
                                )),
                                "CoTaskMemAlloc" => Some((
                                    &ORIG_COM_ALLOC,
                                    {
                                        let g: ComAllocFn = attr_com_alloc;
                                        g as usize
                                    },
                                )),
                                "CoTaskMemReAlloc" => Some((
                                    &ORIG_COM_REALLOC,
                                    {
                                        let g: ComReallocFn = attr_com_realloc;
                                        g as usize
                                    },
                                )),
                                "CoTaskMemFree" => Some((
                                    &ORIG_COM_FREE,
                                    {
                                        let g: ComFreeFn = attr_com_free;
                                        g as usize
                                    },
                                )),
                                "GlobalAlloc" => Some((
                                    &ORIG_GLOB_ALLOC,
                                    {
                                        let g: GlobAllocFn = attr_glob_alloc;
                                        g as usize
                                    },
                                )),
                                "GlobalFree" => Some((
                                    &ORIG_GLOB_FREE,
                                    {
                                        let g: GlobFreeFn = attr_glob_free;
                                        g as usize
                                    },
                                )),
                                _ => None,
                            }
                        };
                        if let Some((orig_cell, tramp)) = hit {
                            let _ = orig_cell.compare_exchange(0, cur, Relaxed, Relaxed);
                            patch_iat_slot(slot, tramp);
                            patched += 1;
                        }
                    }
                    i += 1;
                }
            }
        }
        d = d.add(1);
    }
    patched
}

/// Hook newly-loaded target modules and refresh the attribution range cache.
/// Called once at start and from every snapshot.
pub fn attr_tick() {
    unsafe {
        let mut ranges: Vec<(usize, usize, usize)> = Vec::new();
        for (i, name) in ATTR_MODULES.iter().enumerate() {
            if i == OTHER {
                continue;
            }
            let base = if i == EXE_IDX {
                GetModuleHandleW(std::ptr::null())
            } else {
                let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
                GetModuleHandleW(wide.as_ptr())
            };
            if base.is_null() {
                continue;
            }
            let dos = base as *const u8;
            let lfanew = *(dos.add(0x3C) as *const i32);
            let opt = dos.add(lfanew as usize + 24);
            let size_of_image = *(opt.add(56) as *const u32) as usize;
            ranges.push((base as usize, base as usize + size_of_image, i));
            if !HOOK_SCANNED[i].swap(true, Relaxed) {
                let n = attr_hook_module(base, i);
                HOOK_SLOTS[i].store(n, Relaxed);
            }
        }
        *RANGES.lock().unwrap_or_else(|e| e.into_inner()) = ranges;
    }
}

fn attr_report() -> String {
    let mut s = String::new();
    let mut total_live = 0isize;
    let mut slots_desc = String::new();
    for (i, name) in ATTR_MODULES.iter().enumerate() {
        let slots = HOOK_SLOTS[i].load(Relaxed);
        if slots > 0 {
            slots_desc.push_str(&format!(" {}:{})", name, slots));
        }
        let alloc_b = A_ALLOC_B[i].load(Relaxed);
        let free_b = A_FREE_B[i].load(Relaxed);
        let live = alloc_b as isize - free_b as isize;
        let prev = A_PREV_B[i].swap(alloc_b, Relaxed);
        let d = alloc_b as isize - prev as isize;
        if alloc_b > 0 || live != 0 {
            s.push_str(&format!(
                "ATTR {} live={} alloc={} free={} n={} d_alloc={:+.1}MiB\n",
                name,
                mib(live.max(0) as usize),
                mib(alloc_b),
                mib(free_b.max(0) as usize),
                A_ALLOC_N[i].load(Relaxed),
                d as f64 / 1_048_576.0
            ));
            total_live += live;
        }
    }
    s.push_str(&format!(
        "ATTR-TOTAL live={} over={} hooks={}\n",
        mib(total_live.max(0) as usize),
        T_OVER.load(Relaxed),
        if slots_desc.is_empty() {
            "none".to_string()
        } else {
            slots_desc
        }
    ));
    s
}
