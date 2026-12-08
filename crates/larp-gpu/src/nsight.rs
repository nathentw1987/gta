//! NVIDIA Nsight Graphics interception detection and capture-safe guards.
//!
//! When Nsight Graphics injects its D3D12 interposer (`ngfx-capture-interception.dll`,
//! `Nvda.Graphics.Interception.dll`, `Nomad.Injection.dll`), several host patterns that
//! are safe on bare D3D12 can crash or corrupt captures/replays:
//! - Concurrent creation and destruction of `ID3D12RootSignature` and
//!   `ID3D12PipelineState` across multiple pipeline worker threads can race inside the
//!   interposer and crash with `0xc0000005` during `IUnknown::Release`.
//! - Calling `GetCachedBlob` mid-capture triggers `Unexpected API call mid-capture`.
//! - Reserved (tiled) ray-tracing buffers and a 512 MiB positions pool bloat or break
//!   portable capture serialization/replay.
//! - Arena-packed BLASes, compaction copies into shared arena blocks, and GPU-written
//!   TLAS `InstanceDescs` prevent Nsight from tracking/relocating BLAS GPU virtual
//!   addresses on replay (causing `Expected deep RTAS data` or GPU page faults).
//! - Un-reset closed command lists kept in pools and asynchronous COM drops on
//!   `larp-reaper` can leave serialized lists referencing already-destroyed resource UIDs.
//!
//! Detecting the injected interposer automatically lets `larp` guard those paths with
//! zero overhead on normal runs. Set `LARP_NSIGHT_WORKAROUNDS=0` (or `off`) to disable
//! all guards for bisecting.

use std::mem::ManuallyDrop;
use std::ops::Deref;
use std::sync::{Mutex, MutexGuard, OnceLock};

use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::core::w;

/// Global serialization lock for D3D12 root-signature / PSO COM create & release
/// while Nsight Graphics' D3D12 interposer is active.
static PSO_LOCK: Mutex<()> = Mutex::new(());

fn disabled_by_env(value: Option<&str>) -> bool {
    let Some(v) = value.map(str::trim) else {
        return false;
    };
    v == "0" || v.eq_ignore_ascii_case("off") || v.eq_ignore_ascii_case("false") || v.eq_ignore_ascii_case("no")
}

fn detect() -> Option<&'static str> {
    if disabled_by_env(std::env::var("LARP_NSIGHT_WORKAROUNDS").ok().as_deref()) {
        return None;
    }
    let modules = [
        ("ngfx-capture-interception.dll", w!("ngfx-capture-interception.dll")),
        ("Nvda.Graphics.Interception.dll", w!("Nvda.Graphics.Interception.dll")),
        ("Nomad.Injection.dll", w!("Nomad.Injection.dll")),
    ];
    for (name, wide) in modules {
        // SAFETY: static null-terminated wide string.
        if unsafe { GetModuleHandleW(wide) }.is_ok() {
            return Some(name);
        }
    }
    if std::env::var_os("NV_TPS_LAUNCH_TOKEN").is_some_and(|v| !v.is_empty()) {
        return Some("NV_TPS_LAUNCH_TOKEN");
    }
    None
}

/// Whether NVIDIA Nsight Graphics' D3D12 capture interposer is active in this process.
pub(crate) fn capturing() -> bool {
    static ACTIVE: OnceLock<bool> = OnceLock::new();
    *ACTIVE.get_or_init(|| {
        let found = detect();
        if let Some(via) = found {
            tracing::info!(
                via,
                "Nsight Graphics detected: serializing PSO/RootSignature COM lifecycle, skipping GetCachedBlob writes, \
                 using whole RT buffers, isolating arena BLASes, building TLAS InstanceDescs on CPU, and resetting idle \
                 command lists before COM release (LARP_NSIGHT_WORKAROUNDS=0 to disable)"
            );
        }
        found.is_some()
    })
}

/// Acquires the Nsight PSO/RootSignature COM serialization lock when Nsight Graphics
/// is active; returns `None` with zero contention on normal runs.
pub(crate) fn pso_lock() -> Option<MutexGuard<'static, ()>> {
    capturing().then(|| PSO_LOCK.lock().unwrap_or_else(|e| e.into_inner()))
}

/// A COM handle whose `Drop` (`IUnknown::Release`) is serialized under [`pso_lock`]
/// when Nsight Graphics is active.
pub(crate) struct GuardedCom<T>(ManuallyDrop<T>);

impl<T> GuardedCom<T> {
    pub(crate) fn new(inner: T) -> Self {
        Self(ManuallyDrop::new(inner))
    }
}

impl<T> Deref for GuardedCom<T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<T> Drop for GuardedCom<T> {
    fn drop(&mut self) {
        let _guard = pso_lock();
        // SAFETY: dropped once, here in `Drop`.
        unsafe { ManuallyDrop::drop(&mut self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opt_out_env_values_are_parsed_cleanly() {
        assert!(disabled_by_env(Some("0")));
        assert!(disabled_by_env(Some(" 0 ")));
        assert!(disabled_by_env(Some("off")));
        assert!(disabled_by_env(Some("FALSE")));
        assert!(disabled_by_env(Some("no")));
        assert!(!disabled_by_env(None));
        assert!(!disabled_by_env(Some("")));
        assert!(!disabled_by_env(Some("1")));
        assert!(!disabled_by_env(Some("on")));
    }

    #[test]
    fn guarded_com_drops_inner_exactly_once() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct Counter(Arc<AtomicUsize>);
        impl Drop for Counter {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
        }
        let n = Arc::new(AtomicUsize::new(0));
        {
            let g = GuardedCom::new(Counter(n.clone()));
            assert_eq!(g.0.0.load(Ordering::Relaxed), 0);
        }
        assert_eq!(n.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn pso_lock_serializes_concurrent_critical_sections() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        let active = Arc::new(AtomicUsize::new(0));
        let max_active = Arc::new(AtomicUsize::new(0));
        std::thread::scope(|s| {
            for _ in 0..4 {
                let active = active.clone();
                let max_active = max_active.clone();
                s.spawn(move || {
                    for _ in 0..50 {
                        let _g = PSO_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                        let cur = active.fetch_add(1, Ordering::SeqCst) + 1;
                        max_active.fetch_max(cur, Ordering::SeqCst);
                        std::thread::yield_now();
                        active.fetch_sub(1, Ordering::SeqCst);
                    }
                });
            }
        });
        assert_eq!(max_active.load(Ordering::SeqCst), 1);
    }
}
