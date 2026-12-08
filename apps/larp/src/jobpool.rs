//! Opt-in headroom for the title's parallel job batches under Wine.
//! When the free list is empty, the next batch can hit the breakpoint at
//! title+0x8f67e7. Retarget only the pool initializer's size lookup.

use std::sync::OnceLock;

const MAX_CONTEXTS: u32 = 4096;
const MAX_SCALE: u32 = 64;
type Lookup = extern "system" fn(usize, u32, u32, u32) -> u32;

struct Config {
    lookup: Lookup,
    hash: u32,
    scale: u32,
}

static CONFIG: OnceLock<Config> = OnceLock::new();

fn requested_scale(value: &str) -> Option<u32> {
    let scale = value.trim().parse().ok()?;
    (2..=MAX_SCALE).contains(&scale).then_some(scale)
}

fn scaled_count(count: u32, scale: u32) -> u32 {
    count.saturating_mul(scale).min(MAX_CONTEXTS).max(count)
}

extern "system" fn size_looked_up(table: usize, buckets: u32, hash: u32, default: u32) -> u32 {
    let Some(config) = CONFIG.get() else { return default };
    let count = (config.lookup)(table, buckets, hash, default);
    if hash != config.hash {
        return count;
    }
    let scaled = scaled_count(count, config.scale);
    tracing::info!(count, scaled, scale = config.scale, "job pool: frame batch capacity");
    scaled
}

#[cfg(windows)]
fn on_wine() -> bool {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};

    // SAFETY: ntdll is loaded in every Windows process. Only probe its export.
    unsafe {
        let name: Vec<u16> = "ntdll.dll".encode_utf16().chain([0]).collect();
        let module = GetModuleHandleW(name.as_ptr());
        !module.is_null() && GetProcAddress(module, c"wine_get_version".as_ptr().cast()).is_some()
    }
}

pub fn install(blake3_hex: &str, base: usize) {
    let Ok(value) = std::env::var("LARP_JOBPOOL_SCALE") else { return };
    if matches!(value.trim(), "" | "1") {
        return;
    }
    let Some(scale) = requested_scale(&value) else {
        tracing::warn!("LARP_JOBPOOL_SCALE expects a whole number from 1 to {MAX_SCALE}");
        return;
    };
    #[cfg(windows)]
    if !on_wine() {
        return;
    }
    let Some(pool) = larp_game::hooks::hooks(blake3_hex).and_then(|hooks| hooks.job_pool) else {
        return;
    };
    // SAFETY: the exact title image hash selects the lookup and signature.
    let lookup = unsafe { std::mem::transmute::<usize, Lookup>(base + pool.lookup) };
    if CONFIG.set(Config { lookup, hash: pool.hash, scale }).is_err() {
        return;
    }
    // SAFETY: the title has yet to run and call_site checks the original bytes.
    if let Err(error) = unsafe {
        larp_loader::call_site(
            base + pool.size_lookup.rva,
            &pool.size_lookup.bytes,
            size_looked_up as *const () as usize,
        )
    } {
        tracing::warn!(%error, "job pool: could not install the capacity hook");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_requires_explicit_opt_in() {
        for value in ["", "1", "0", "65", "invalid"] {
            assert_eq!(requested_scale(value), None);
        }
        assert_eq!(requested_scale(" 2 "), Some(2));
        assert_eq!(requested_scale("64"), Some(64));
    }

    #[test]
    fn scale_doubles_the_observed_pool_and_bounds_growth() {
        assert_eq!(scaled_count(3, 2), 6);
        assert_eq!(scaled_count(3000, 2), MAX_CONTEXTS);
        assert_eq!(scaled_count(5000, 2), 5000);
        assert!(u64::from(MAX_CONTEXTS) * 0x9660 < u64::from(u32::MAX));
    }
}
