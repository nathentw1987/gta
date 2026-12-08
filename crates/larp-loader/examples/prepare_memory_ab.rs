//! Synthetic A/B for borrowed versus owned PE preparation.
//!
//! Run with: cargo run --release -p larp-loader --example prepare_memory_ab

use std::alloc::{GlobalAlloc, Layout, System};
use std::error::Error;
use std::hint::black_box;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use larp_loader::{prepare, prepare_owned};

const IMAGE_BYTES: usize = 114_700_000;
const ITERATIONS: usize = 5;

static LIVE_BYTES: AtomicUsize = AtomicUsize::new(0);
static PEAK_BYTES: AtomicUsize = AtomicUsize::new(0);

struct CountingAllocator;

fn add_live(bytes: usize) {
    let live = LIVE_BYTES.fetch_add(bytes, Ordering::Relaxed) + bytes;
    let mut peak = PEAK_BYTES.load(Ordering::Relaxed);
    while live > peak {
        match PEAK_BYTES.compare_exchange_weak(peak, live, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => break,
            Err(actual) => peak = actual,
        }
    }
}

// SAFETY: allocation ownership and pointer validity are delegated unchanged to `System`;
// the atomics only observe live allocation sizes.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the GlobalAlloc caller provides a valid layout.
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            add_live(layout.size());
        }
        ptr
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the GlobalAlloc caller provides a valid layout.
        let ptr = unsafe { System.alloc_zeroed(layout) };
        if !ptr.is_null() {
            add_live(layout.size());
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: the GlobalAlloc caller provides the original pointer/layout pair.
        unsafe { System.dealloc(ptr, layout) };
        LIVE_BYTES.fetch_sub(layout.size(), Ordering::Relaxed);
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: the GlobalAlloc caller provides a live pointer/layout pair from this allocator.
        let new_ptr = unsafe { System.realloc(ptr, layout, new_size) };
        if !new_ptr.is_null() {
            if new_size >= layout.size() {
                add_live(new_size - layout.size());
            } else {
                LIVE_BYTES.fetch_sub(layout.size() - new_size, Ordering::Relaxed);
            }
        }
        new_ptr
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

fn measure_borrowed(input: &[u8]) -> Result<(Duration, usize), Box<dyn Error>> {
    let baseline = LIVE_BYTES.load(Ordering::Relaxed);
    PEAK_BYTES.store(baseline, Ordering::Relaxed);
    let start = Instant::now();
    let prepared = prepare(input)?;
    let elapsed = start.elapsed();
    black_box(&prepared);
    let extra_live = PEAK_BYTES.load(Ordering::Relaxed).saturating_sub(baseline);
    drop(prepared);
    Ok((elapsed, extra_live))
}

fn measure_owned(input: Vec<u8>) -> Result<(Duration, usize), Box<dyn Error>> {
    let baseline = LIVE_BYTES.load(Ordering::Relaxed);
    PEAK_BYTES.store(baseline, Ordering::Relaxed);
    let start = Instant::now();
    let prepared = prepare_owned(input)?;
    let elapsed = start.elapsed();
    black_box(&prepared);
    let extra_live = PEAK_BYTES.load(Ordering::Relaxed).saturating_sub(baseline);
    drop(prepared);
    Ok((elapsed, extra_live))
}

fn median_duration(samples: &mut [Duration]) -> Duration {
    samples.sort_unstable();
    samples[samples.len() / 2]
}

fn median_usize(samples: &mut [usize]) -> usize {
    samples.sort_unstable();
    samples[samples.len() / 2]
}

fn synthetic_pe(file_size: usize) -> Vec<u8> {
    const PE: usize = 0x80;
    const FILE: usize = PE + 4;
    const OPTIONAL: usize = FILE + 20;
    const SECTION: usize = OPTIONAL + 0xF0;

    assert!(file_size >= 0x400);
    let mut bytes = vec![0; file_size];
    bytes[..2].copy_from_slice(b"MZ");
    put_u32(&mut bytes, 0x3C, PE as u32);
    bytes[PE..PE + 4].copy_from_slice(b"PE\0\0");

    put_u16(&mut bytes, FILE, 0x8664);
    put_u16(&mut bytes, FILE + 2, 1);
    put_u16(&mut bytes, FILE + 16, 0xF0);
    put_u16(&mut bytes, FILE + 18, 0x0022);

    put_u16(&mut bytes, OPTIONAL, 0x020B);
    put_u32(&mut bytes, OPTIONAL + 4, 0x200);
    put_u32(&mut bytes, OPTIONAL + 16, 0x1000);
    put_u32(&mut bytes, OPTIONAL + 20, 0x1000);
    put_u64(&mut bytes, OPTIONAL + 24, 0x140000000);
    put_u32(&mut bytes, OPTIONAL + 32, 0x1000);
    put_u32(&mut bytes, OPTIONAL + 36, 0x200);
    put_u32(&mut bytes, OPTIONAL + 56, 0x2000);
    put_u32(&mut bytes, OPTIONAL + 60, 0x200);
    put_u16(&mut bytes, OPTIONAL + 68, 3);
    put_u16(&mut bytes, OPTIONAL + 70, 0x0140);
    put_u64(&mut bytes, OPTIONAL + 72, 0x100000);
    put_u64(&mut bytes, OPTIONAL + 80, 0x1000);
    put_u64(&mut bytes, OPTIONAL + 88, 0x100000);
    put_u64(&mut bytes, OPTIONAL + 96, 0x1000);
    put_u32(&mut bytes, OPTIONAL + 108, 16);

    bytes[SECTION..SECTION + 5].copy_from_slice(b".text");
    put_u32(&mut bytes, SECTION + 8, 0x200);
    put_u32(&mut bytes, SECTION + 12, 0x1000);
    put_u32(&mut bytes, SECTION + 16, 0x200);
    put_u32(&mut bytes, SECTION + 20, 0x200);
    put_u32(&mut bytes, SECTION + 36, 0x60000020);
    bytes
}

fn put_u16(bytes: &mut [u8], at: usize, value: u16) {
    bytes[at..at + 2].copy_from_slice(&value.to_le_bytes());
}

fn put_u32(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn put_u64(bytes: &mut [u8], at: usize, value: u64) {
    bytes[at..at + 8].copy_from_slice(&value.to_le_bytes());
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut borrowed_times = Vec::with_capacity(ITERATIONS);
    let mut borrowed_peaks = Vec::with_capacity(ITERATIONS);
    for _ in 0..ITERATIONS {
        let input = synthetic_pe(IMAGE_BYTES);
        let (elapsed, extra_live) = measure_borrowed(&input)?;
        borrowed_times.push(elapsed);
        borrowed_peaks.push(extra_live);
    }

    let mut owned_times = Vec::with_capacity(ITERATIONS);
    let mut owned_peaks = Vec::with_capacity(ITERATIONS);
    for _ in 0..ITERATIONS {
        let input = synthetic_pe(IMAGE_BYTES);
        let (elapsed, extra_live) = measure_owned(input)?;
        owned_times.push(elapsed);
        owned_peaks.push(extra_live);
    }

    let borrowed_time = median_duration(&mut borrowed_times);
    let owned_time = median_duration(&mut owned_times);
    let borrowed_peak = median_usize(&mut borrowed_peaks);
    let owned_peak = median_usize(&mut owned_peaks);

    println!("Synthetic PE: {IMAGE_BYTES} bytes; iterations: {ITERATIONS}");
    println!(
        "borrowed: median {:.2} ms; peak additional live allocation: {} bytes",
        borrowed_time.as_secs_f64() * 1_000.0,
        borrowed_peak
    );
    println!(
        "owned:    median {:.2} ms; peak additional live allocation: {} bytes",
        owned_time.as_secs_f64() * 1_000.0,
        owned_peak
    );
    println!(
        "difference: {:.2} ms; {} fewer peak additional bytes",
        (borrowed_time.as_secs_f64() - owned_time.as_secs_f64()) * 1_000.0,
        borrowed_peak.saturating_sub(owned_peak)
    );
    Ok(())
}
