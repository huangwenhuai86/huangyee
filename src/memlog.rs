//! Temporary allocation profiling for the +58MB memory-growth investigation.
//! Counts every heap allocation by size class and samples backtraces
//! (1 in 4096), logging periodic snapshots to a file so growth can be
//! attributed to call sites. Remove this module and the `#[global_allocator]`
//! hook in main.rs once the diagnosis is done.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicIsize, AtomicUsize, Ordering::Relaxed};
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
}

fn maybe_sample(size: usize) {
    if CAPTURING.with(|c| c.get()) {
        return;
    }
    let n = SAMPLE_SEQ.fetch_add(1, Relaxed);
    if n & SAMPLE_MASK != 0 {
        return;
    }
    CAPTURING.with(|c| c.set(true));
    let text = std::backtrace::Backtrace::force_capture().to_string();
    CAPTURING.with(|c| c.set(false));
    let key = make_key(&text);
    if key.is_empty() {
        return;
    }
    let mut map = bt_store().lock().unwrap_or_else(|e| e.into_inner());
    let entry = map.entry(key).or_insert(Stats { count: 0, bytes: 0 });
    entry.count += 1;
    entry.bytes += size as u64;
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
    for (i, live_b, n) in buckets.iter().take(6) {
        buf.push_str(&format!(
            "BUCKET {} live={} n={}\n",
            BUCKET_LABELS[*i],
            mib(*live_b),
            n
        ));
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
    let _ = file.write_all(buf.as_bytes());
    let _ = file.flush();
}
