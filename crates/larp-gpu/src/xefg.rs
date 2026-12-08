//! Native Windows AMD XeSS frame generation (F10: XeSS, 2x to 4x) from
//! Intel's `libxess_fg.dll` and `libxell.dll` in `LARP_XESS_PATH`. Unlike [`crate::dlssfg`], whose own pacer shows
//! the frames it generates, XeSS FG is a swap chain: Intel's proxy is made in place of ours ([`swap_chain`]) and
//! generates and paces the frames itself at each present. It needs Intel's latency library (XeLL) beside it, whose
//! markers carry each frame's present id.
//!
//! Each frame's inputs are the ones the upscaler's dispatch gives frame generation ([`crate::dlssfg::dispatched`]:
//! our copies of its depth and motion vectors, its jitter and motion-vector scale, the camera), tagged on the list
//! that copies the frame into the back buffer ([`tag`]), with the picture before the title's interface planes as the
//! HUD-less picture: the interface is kept out of the generated frames. Works with any upscaler of the layer's (FSR,
//! XeSS, DLSS), not with the title's own (no dispatch of ours gives the inputs).
//!
//! Ported from MrEikka/jaxe (GPL-3.0, as larp), `crates/jaxe-gpu/src/xefg.rs`. While its swap chain presents,
//! FSR/DLSS frame generation ([`crate::dlssfg`]) and AMD's swap chain ([`crate::fsrfg`]) stay off: one generator.

use std::ffi::{CStr, c_char, c_void};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D12::{D3D12_FENCE_FLAG_NONE, D3D12_RESOURCE_STATES, ID3D12CommandQueue, ID3D12Device, ID3D12Fence, ID3D12Resource};
use windows::Win32::Graphics::Dxgi::{DXGI_SWAP_CHAIN_DESC1, IDXGIFactory2, IDXGISwapChain3, IDXGISwapChain4};
use windows::core::{GUID, Interface};

type Handle = *mut c_void;
pub(crate) mod motion;
pub(crate) mod latency;
mod completion;
type LogFn = unsafe extern "C" fn(*const c_char, u32, *mut c_void);

const SUCCESS: i32 = 0;
// xefg_swapchain.h, xefg_swapchain_d3d12.h, xell.h (XeSS SDK 3.0).
const INIT_INVERTED_DEPTH: u32 = 1 << 0;
const INIT_HIGH_RES_MV: u32 = 1 << 2;
const INIT_JITTERED_MV: u32 = 1 << 4;
const RES_HUDLESS_COLOR: u32 = 0;
const RES_DEPTH: u32 = 1;
const RES_MOTION_VECTOR: u32 = 2;
const RV_ONLY_NOW: u32 = 1;
const UI_MODE_BACKBUFFER_HUDLESS: u32 = 4;
const LOG_WARNING: u32 = 2;
const XELL_SIMULATION_START: u32 = 0;
const XELL_SIMULATION_END: u32 = 1;
const XELL_RENDERSUBMIT_START: u32 = 2;
const XELL_RENDERSUBMIT_END: u32 = 3;
const XELL_PRESENT_START: u32 = 4;
const XELL_PRESENT_END: u32 = 5;

#[repr(C)]
struct InitParams {
    application_swap_chain: *mut c_void,
    init_flags: u32,
    max_interpolated_frames: u32,
    creation_node_mask: u32,
    visible_node_mask: u32,
    temp_buffer_heap: *mut c_void,
    buffer_heap_offset: u64,
    temp_texture_heap: *mut c_void,
    texture_heap_offset: u64,
    pipeline_library: *mut c_void,
    ui_mode: u32,
}

#[repr(C)]
struct ResourceData {
    kind: u32,
    validity: u32,
    base: [u32; 2],
    size: [u32; 2],
    resource: *mut c_void,
    incoming_state: i32,
}

#[repr(C)]
struct FrameConstants {
    view: [f32; 16],
    projection: [f32; 16],
    jitter: [f32; 2],
    motion_scale: [f32; 2],
    reset_history: u32,
    frame_render_time: f32,
}

#[repr(C)]
#[derive(Default)]
struct PresentStatus {
    frames_presented: u32,
    frame_gen_result: i32,
    is_frame_gen_enabled: u32,
}

#[repr(C)]
#[derive(Default)]
struct Properties {
    required_descriptor_count: u32,
    temp_buffer_heap_size: u64,
    temp_texture_heap_size: u64,
    constant_buffer_size: u64,
    max_supported_interpolations: u32,
}

#[repr(C)]
#[derive(Default)]
struct Version {
    major: u16,
    minor: u16,
    patch: u16,
    reserved: u16,
}

#[repr(C)]
struct SleepParams {
    minimum_interval_us: u32,
    bits: u32,
}

const _: () = {
    assert!(size_of::<InitParams>() == 72);
    assert!(size_of::<ResourceData>() == 40);
    assert!(size_of::<FrameConstants>() == 152);
    assert!(size_of::<Properties>() == 40);
};

struct Api {
    create: unsafe extern "C" fn(*mut c_void, *mut Handle) -> i32,
    destroy: unsafe extern "C" fn(Handle) -> i32,
    xell_destroy: unsafe extern "C" fn(Handle) -> i32,
    set_logging: unsafe extern "C" fn(Handle, u32, LogFn, *mut c_void) -> i32,
    set_latency: unsafe extern "C" fn(Handle, Handle) -> i32,
    init_from_desc: unsafe extern "C" fn(Handle, HWND, *const DXGI_SWAP_CHAIN_DESC1, *const c_void, *mut c_void, *mut c_void, *const InitParams) -> i32,
    swap_chain_ptr: unsafe extern "C" fn(Handle, *const GUID, *mut *mut c_void) -> i32,
    properties: unsafe extern "C" fn(Handle, *mut Properties) -> i32,
    set_interpolated: unsafe extern "C" fn(Handle, u32) -> i32,
    set_enabled: unsafe extern "C" fn(Handle, u32) -> i32,
    tag_resource: unsafe extern "C" fn(Handle, *mut c_void, u32, *const ResourceData) -> i32,
    tag_constants: unsafe extern "C" fn(Handle, u32, *const FrameConstants) -> i32,
    set_present_id: unsafe extern "C" fn(Handle, u32) -> i32,
    last_status: unsafe extern "C" fn(Handle, *mut PresentStatus) -> i32,
    xell_create: unsafe extern "C" fn(*mut c_void, *mut Handle) -> i32,
    xell_sleep_mode: unsafe extern "C" fn(Handle, *const SleepParams) -> i32,
    xell_sleep: unsafe extern "C" fn(Handle, u32) -> i32,
    xell_marker: unsafe extern "C" fn(Handle, u32, u32) -> i32,
}

static API: OnceLock<Result<Api, String>> = OnceLock::new();
static VERSION: OnceLock<String> = OnceLock::new();

pub(crate) fn selected() -> bool {
    crate::dlssfg::chosen() == crate::dlssfg::Generator::Xess
}

fn requested_multiplier(generated: u32) -> u32 {
    if generated == 0 { 0 } else { generated.min(3) + 1 }
}

fn asked() -> u32 {
    if selected() { requested_multiplier(crate::dlssfg::asked()) } else { 0 }
}

static MAX_INTERPOLATIONS: AtomicU32 = AtomicU32::new(0);

pub(crate) fn available() -> Result<u32, String> {
    if crate::host::on_wine() || !crate::host::host_if_initialized().is_some_and(|h| h.is_amd()) {
        return Err("native XeSS FG currently supports Windows AMD only".to_owned());
    }
    let dir = std::env::var_os("LARP_XESS_PATH").map(std::path::PathBuf::from).ok_or("LARP_XESS_PATH unset")?;
    if !dir.join("libxess_fg.dll").is_file() || !dir.join("libxell.dll").is_file() {
        return Err("XeSS FG and XeLL runtime files are missing".to_owned());
    }
    let actual = MAX_INTERPOLATIONS.load(Relaxed);
    if actual > 0 { return Ok(actual.min(3)); }
    Ok(if dir.join("larp_xess_mfg.dll").is_file() && dir.join("MFGUnlocker.payload.dll").is_file() { 3 } else { 1 })
}

pub(crate) fn menu_status() -> String {
    let requested = asked();
    let running = held();
    let Some(r) = running.as_ref() else {
        return larp_core::i18n::text("status.fg_xess_unavailable").to_owned();
    };
    if requested == 0 {
        return larp_core::i18n::text("status.fg_xess_off").to_owned();
    }
    if let Some((_, code)) = r.refused {
        return larp_core::i18n::format("status.fg_xess_rejected", &[&code]);
    }
    let maximum = r.maximum + 1;
    let effective = requested.min(maximum);
    let shown = SHOWN_EACH.load(Relaxed);
    let mut status = if shown > 1 && shown == effective && r.enabled {
        larp_core::i18n::format("status.fg_xess_active", &[&effective])
    } else {
        larp_core::i18n::format("status.fg_xess_waiting", &[&effective])
    };
    if crate::dlssfg::asked() + 1 > maximum {
        status.push(' ');
        status.push_str(&larp_core::i18n::format("status.fg_most", &[&maximum]));
    }
    status
}

/// XeSS frame generation is asked for in this run (the upscaler dispatch then gathers its inputs).
pub(crate) fn on() -> bool {
    asked() > 0 && presents()
}

/// Intel's swap chain presents in this run (made at the swap chain's creation).
pub(crate) fn presents() -> bool {
    ACTIVE.load(Relaxed)
}

/// The frames shown to each of the title's while XeSS FG generates now (0: not generating).
static SHOWN_EACH: AtomicU32 = AtomicU32::new(0);
static GENERATED: AtomicU64 = AtomicU64::new(0);

/// For the overlay: XeSS FG's version and the multiplier while it generates.
pub(crate) fn status() -> Option<(String, u32)> {
    let each = SHOWN_EACH.load(Relaxed);
    (each > 1).then(|| (VERSION.get().cloned().unwrap_or_default(), each))
}

fn load() -> Result<Api, String> {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW};
    let dir = std::env::var("LARP_XESS_PATH").ok().filter(|p| !p.trim().is_empty()).ok_or("LARP_XESS_PATH unset")?;
    let open = |name: &str| -> Result<_, String> {
        let path = format!(r"{}\{name}", dir.trim_end_matches(['\\', '/']));
        let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
        // SAFETY: a terminated path.
        let module = unsafe { LoadLibraryExW(wide.as_ptr(), null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH) };
        if module.is_null() { Err(format!("no {path}")) } else { Ok(module) }
    };
    let xell = open("libxell.dll")?;
    let fg = open("libxess_fg.dll")?;
    let find = |m, name: &CStr| -> Result<usize, String> {
        // SAFETY: a loaded module and a terminated name.
        unsafe { GetProcAddress(m, name.as_ptr().cast()) }.map(|f| f as usize).ok_or_else(|| format!("no {}", name.to_string_lossy()))
    };
    macro_rules! f {
        ($m:expr, $n:literal) => {
            // SAFETY: the SDK's export of the field's signature.
            unsafe { std::mem::transmute::<usize, _>(find($m, $n)?) }
        };
    }
    let mut v = Version::default();
    let get_version: unsafe extern "C" fn(*mut Version) -> i32 = f!(fg, c"xefgSwapChainGetVersion");
    // SAFETY: room for the answer.
    if unsafe { get_version(&mut v) } == SUCCESS {
        let _ = VERSION.set(format!("{}.{}.{}", v.major, v.minor, v.patch));
    }
    Ok(Api {
        create: f!(fg, c"xefgSwapChainD3D12CreateContext"),
        destroy: f!(fg, c"xefgSwapChainDestroy"),
        xell_destroy: f!(xell, c"xellDestroyContext"),
        set_logging: f!(fg, c"xefgSwapChainSetLoggingCallback"),
        set_latency: f!(fg, c"xefgSwapChainSetLatencyReduction"),
        init_from_desc: f!(fg, c"xefgSwapChainD3D12InitFromSwapChainDesc"),
        swap_chain_ptr: f!(fg, c"xefgSwapChainD3D12GetSwapChainPtr"),
        properties: f!(fg, c"xefgSwapChainGetProperties"),
        set_interpolated: f!(fg, c"xefgSwapChainSetNumInterpolatedFrames"),
        set_enabled: f!(fg, c"xefgSwapChainSetEnabled"),
        tag_resource: f!(fg, c"xefgSwapChainD3D12TagFrameResource"),
        tag_constants: f!(fg, c"xefgSwapChainTagFrameConstants"),
        set_present_id: f!(fg, c"xefgSwapChainSetPresentId"),
        last_status: f!(fg, c"xefgSwapChainGetLastPresentStatus"),
        xell_create: f!(xell, c"xellD3D12CreateContext"),
        xell_sleep_mode: f!(xell, c"xellSetSleepMode"),
        xell_sleep: f!(xell, c"xellSleep"),
        xell_marker: f!(xell, c"xellAddMarkerData"),
    })
}

/// Initialize only the model/unlock helper; it never takes over presentation or hooks an upscaler.
fn enable_mfg(device: &ID3D12Device) -> bool {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryExW, LOAD_WITH_ALTERED_SEARCH_PATH};
    static READY: OnceLock<bool> = OnceLock::new();
    *READY.get_or_init(|| {
        let Some(dir) = std::env::var_os("LARP_XESS_PATH") else { return false };
        let dir = std::path::PathBuf::from(dir);
        let wide = |path: &std::path::Path| path.as_os_str().to_string_lossy().encode_utf16().chain([0]).collect::<Vec<_>>();
        // SAFETY: terminated paths; SDK modules were loaded successfully by api().
        unsafe {
            let fg = GetModuleHandleW(wide(&dir.join("libxess_fg.dll")).as_ptr());
            let ll = GetModuleHandleW(wide(&dir.join("libxell.dll")).as_ptr());
            let helper = LoadLibraryExW(wide(&dir.join("larp_xess_mfg.dll")).as_ptr(), null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH);
            let Some(entry) = GetProcAddress(helper, c"LarpXeMfgInitialize".as_ptr().cast()) else {
                tracing::error!("XeSS MFG: model helper missing");
                return false;
            };
            type Initialize = unsafe extern "C" fn(*mut c_void, *mut c_void, *const u16, *mut c_void, u32, *mut c_char, u32) -> i32;
            let initialize: Initialize = std::mem::transmute(entry);
            let mut error = [0i8; 512];
            let result = initialize(fg.cast(), ll.cast(), wide(&dir.join("MFGUnlocker.payload.dll")).as_ptr(), device.as_raw(), 3, error.as_mut_ptr(), error.len() as u32);
            if result != 0 {
                tracing::error!(reason = %CStr::from_ptr(error.as_ptr()).to_string_lossy(), "XeSS MFG: model unlock rejected");
            }
            result == 0
        }
    })
}

/// Restore software pacing for extra outputs in the native multi-frame helper.
/// Registered after SDK init, before the first generated frame can be presented.
fn register_extra_pacing(context: Handle, device: &ID3D12Device) {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    let Some(dir) = std::env::var_os("LARP_XESS_PATH") else { return };
    let path = std::path::PathBuf::from(dir).join("larp_xess_mfg.dll");
    let path: Vec<u16> = path.as_os_str().to_string_lossy().encode_utf16().chain([0]).collect();
    // SAFETY: the initialized model helper is pinned for process lifetime;
    // this export accepts the SDK context and native device we own.
    unsafe {
        let helper = GetModuleHandleW(path.as_ptr());
        let Some(entry) = GetProcAddress(helper, c"LarpXeMfgRegisterPacing".as_ptr().cast()) else {
            tracing::warn!("XeSS extra pacing: helper export missing");
            return;
        };
        type Register = unsafe extern "C" fn(Handle, *mut c_void, *mut c_char, u32) -> i32;
        let register: Register = std::mem::transmute(entry);
        let mut error = [0i8; 512];
        if register(context, device.as_raw(), error.as_mut_ptr(), error.len() as u32) == 0 {
            tracing::info!("XeSS extra pacing: generated outputs use the SDK's existing software deadlines");
        } else {
            tracing::warn!(reason = %CStr::from_ptr(error.as_ptr()).to_string_lossy(), "XeSS extra pacing: registration refused");
        }
    }
}

fn api() -> Option<&'static Api> {
    match API.get_or_init(load) {
        Ok(api) => Some(api),
        Err(why) => {
            static SAID: AtomicBool = AtomicBool::new(false);
            if !SAID.swap(true, Relaxed) {
                tracing::warn!(why, "XeSS frame generation: not loaded; frames are presented as they are");
            }
            None
        }
    }
}

unsafe extern "C" fn log(message: *const c_char, level: u32, _: *mut c_void) {
    if message.is_null() {
        return;
    }
    // SAFETY: the SDK passes a terminated message for the call.
    let text = unsafe { CStr::from_ptr(message) }.to_string_lossy();
    if level >= 3 {
        tracing::warn!(%text, "XeSS frame generation");
    } else {
        tracing::info!(%text, "XeSS frame generation");
    }
}

/// The running context: XeSS FG's and XeLL's, the present id both carry, the flags it was made with.
struct Running {
    fg: Handle,
    xell: Handle,
    queue: ID3D12CommandQueue,
    fence: ID3D12Fence,
    completion: completion::Completion,
    _retained_proxy: Option<IDXGISwapChain4>,
    id: u32,
    flags: u32,
    enabled: bool,
    tagged: bool,
    interpolated: u32,
    maximum: u32,
    refused: Option<(u32, i32)>,
    /// The frame id last given to `xellSleep`.
    slept: Option<u32>,
    meter: Meter,
}

/// What a log line every 5 s says of the presents through Intel's swap chain: the times between them, the pictures
/// shown, XeLL's waits, and the frames generation paused for (no inputs, or switched off and on again).
struct Meter {
    start: std::time::Instant,
    last: Option<std::time::Instant>,
    presents: u32,
    shown: u64,
    longest_ms: f32,
    over_50: u32,
    over_100: u32,
    untagged: u32,
    pauses: u32,
    sleep_ms: f64,
    sleep_longest_ms: f32,
}

impl Meter {
    fn new() -> Meter {
        Meter {
            start: std::time::Instant::now(),
            last: None,
            presents: 0,
            shown: 0,
            longest_ms: 0.0,
            over_50: 0,
            over_100: 0,
            untagged: 0,
            pauses: 0,
            sleep_ms: 0.0,
            sleep_longest_ms: 0.0,
        }
    }

    fn presented(&mut self, shown: u32) {
        let now = std::time::Instant::now();
        if let Some(last) = self.last {
            let ms = now.duration_since(last).as_secs_f32() * 1000.0;
            self.longest_ms = self.longest_ms.max(ms);
            self.over_50 += u32::from(ms > 50.0);
            self.over_100 += u32::from(ms > 100.0);
        }
        self.last = Some(now);
        self.presents += 1;
        self.shown += u64::from(shown.max(1));
        let secs = now.duration_since(self.start).as_secs_f64();
        if secs >= 5.0 {
            tracing::info!(
                "XeSS frame generation: {:.1} presents a second, {:.1} pictures shown; between presents longest {:.1} ms, {} over 50 ms, {} over 100 ms; {} without inputs, {} paused; present-thread XeLL waited {:.1} ms a present, longest {:.1}",
                f64::from(self.presents) / secs,
                self.shown as f64 / secs,
                self.longest_ms,
                self.over_50,
                self.over_100,
                self.untagged,
                self.pauses,
                self.sleep_ms / f64::from(self.presents.max(1)),
                self.sleep_longest_ms,
            );
            let last = self.last;
            *self = Meter::new();
            self.last = last;
        }
    }
}

// SAFETY: used under the presenter's lock, one thread at a time.
unsafe impl Send for Running {}

static ACTIVE: AtomicBool = AtomicBool::new(false);
static RUNNING: Mutex<Option<Running>> = Mutex::new(None);

fn held() -> std::sync::MutexGuard<'static, Option<Running>> {
    RUNNING.lock().unwrap_or_else(|e| e.into_inner())
}

/// Intel's proxy swap chain for `hwnd` in place of a plain one, when XeSS FG is asked for; `None` (asked for or
/// not) leaves the plain one to the caller. Depth inverted, motion vectors at render size without jitter: the
/// title's (1.0.2.1); a frame of another kind is presented without generation.
pub(crate) fn swap_chain(
    factory: &IDXGIFactory2,
    device: &ID3D12Device,
    queue: &ID3D12CommandQueue,
    hwnd: HWND,
    desc: &DXGI_SWAP_CHAIN_DESC1,
    supported: bool,
) -> Option<IDXGISwapChain3> {
    // Keep a disabled proxy when XeSS is selected with generation off, so F10
    // can enable it later without replacing a live application's swap chain.
    if !supported || !selected() {
        return None;
    }
    // An unretired context (failed initialization or device loss) is retained;
    // it must never be overwritten while SDK workers could still use it.
    if held().is_some() { return None; }
    let api = api()?;
    // SAFETY: private completion fence on the initialization queue's device.
    let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.ok()?;
    // Prepare the multi-frame model before context creation even at 2x/off;
    // this gives the same live 2x/3x/4x choices throughout this process.
    let unlocked = enable_mfg(device);
    if asked() > 2 && !unlocked {
        tracing::error!(asked = asked(), "XeSS MFG: unlock failed; select 2x and restart to use stock XeSS");
        return None;
    }
    let mut xell = null_mut();
    // SAFETY: the host device and room for the handle.
    if unsafe { (api.xell_create)(device.as_raw(), &mut xell) } != SUCCESS || xell.is_null() {
        tracing::warn!("XeSS frame generation: XeLL could not be made; presenting without it");
        return None;
    }
    // SAFETY: a made XeLL context. Latency reduction on (`bLowLatencyMode`, bit 0): Intel's swap chain generates
    // nothing while it is off ("Frame generation will be disabled if XeLL is not initialized and enabled",
    // xess_fg_developer_guide); each frame id is first given to `xellSleep` ([`sleep`]).
    if unsafe { (api.xell_sleep_mode)(xell, &SleepParams { minimum_interval_us: 0, bits: 1 }) } != SUCCESS {
        unsafe { (api.xell_destroy)(xell) };
        tracing::warn!("XeSS frame generation: XeLL low latency could not be enabled");
        return None;
    }
    let mut fg = null_mut();
    // SAFETY: as above.
    if unsafe { (api.create)(device.as_raw(), &mut fg) } != SUCCESS || fg.is_null() {
        unsafe { (api.xell_destroy)(xell) };
        tracing::warn!("XeSS frame generation: not supported on this device; presenting without it");
        return None;
    }
    let mut props = Properties::default();
    let interpolated = asked().saturating_sub(1).max(1);
    if unsafe { (api.properties)(fg, &mut props) } != SUCCESS || props.max_supported_interpolations < interpolated {
        tracing::error!(asked = asked(), supported = props.max_supported_interpolations + 1, "XeSS frame generation: requested count is unavailable");
        unsafe { (api.destroy)(fg); (api.xell_destroy)(xell); }
        return None;
    }
    MAX_INTERPOLATIONS.store(props.max_supported_interpolations.min(3), Relaxed);
    let flags = INIT_INVERTED_DEPTH;
    let params = InitParams {
        application_swap_chain: null_mut(),
        init_flags: flags,
        // The most the card offers (a fixed number past it is refused: "invalid argument" off Intel cards, which
        // offer one); the multiplier asked is set below within it.
        max_interpolated_frames: u32::MAX,
        creation_node_mask: 0,
        visible_node_mask: 0,
        temp_buffer_heap: null_mut(),
        buffer_heap_offset: 0,
        temp_texture_heap: null_mut(),
        texture_heap_offset: 0,
        pipeline_library: null_mut(),
        ui_mode: UI_MODE_BACKBUFFER_HUDLESS,
    };
    let mut running = Running { fg, xell, queue: queue.clone(), fence,
        completion: completion::Completion::default(), _retained_proxy: None, id: 0, flags,
        enabled: false, tagged: false, interpolated,
        maximum: props.max_supported_interpolations.min(3), refused: None,
        slept: None, meter: Meter::new() };
    let mut chain = null_mut();
    // SAFETY: live handles; the description, factory and queue outlive the call.
    let code = unsafe {
        (api.set_logging)(fg, LOG_WARNING, log, null_mut());
        let mut code = (api.set_latency)(fg, xell);
        if code == SUCCESS { code = (api.init_from_desc)(fg, hwnd, desc, null(), queue.as_raw(), factory.as_raw(), &params); }
        if code == SUCCESS { code = (api.set_interpolated)(fg, interpolated); }
        if code == SUCCESS { code = (api.set_enabled)(fg, 0); }
        if code == SUCCESS { (api.swap_chain_ptr)(fg, &IDXGISwapChain4::IID, &mut chain) } else { code }
    };
    if code != SUCCESS || chain.is_null() {
        // Initialization itself may have submitted work. Retain any returned
        // interface until the initialization queue drains, then release it
        // before destroying the SDK contexts.
        if !chain.is_null() { running._retained_proxy = Some(unsafe { IDXGISwapChain4::from_raw(chain) }); }
        let complete = queue_complete(&mut running);
        if complete { drop(running._retained_proxy.take()); }
        if !complete || !destroy(api, &mut running) {
            *held() = Some(running);
            tracing::warn!("XeSS: retaining an unretired initialization until process exit");
        }
        tracing::warn!(code, "XeSS frame generation: its swap chain could not be made; presenting without it");
        return None;
    }
    // SAFETY: the SDK returns an IDXGISwapChain4 reference; IDXGISwapChain3 is
    // its inherited interface, so the same vtable and owned reference apply.
    let chain = unsafe { IDXGISwapChain3::from_raw(chain) };
    register_extra_pacing(fg, device);
    tracing::info!(
        version = VERSION.get().map_or("?", String::as_str),
        asked = asked(),
        most = props.max_supported_interpolations + 1,
        multiplier = interpolated + 1,
        "XeSS frame generation: its swap chain presents"
    );
    *held() = Some(running);
    ACTIVE.store(true, Relaxed);
    latency::install(xell, api.xell_sleep, api.xell_marker);
    SHOWN_EACH.store(0, Relaxed);
    Some(chain)
}

fn queue_complete(r: &mut Running) -> bool {
    // Same queue used by TagFrameResource. The SDK owns the internal present
    // queue and its teardown; an application fence cannot stand in for that.
    r.completion.wait(
        |value| unsafe { r.queue.Signal(&r.fence, value) }.is_ok(),
        || unsafe { r.fence.GetCompletedValue() },
        std::time::Duration::from_millis(16),
    )
}

/// Before ResizeBuffers, retain all resources on a failed/unfinished fence.
pub(crate) fn before_resize() -> bool {
    if !presents() { return true; }
    let mut running = held();
    let Some(r) = running.as_mut() else { return true };
    let Some(api) = api() else { return false };
    set_enabled(api, r, false) && queue_complete(r)
}

/// Called while the host still owns the proxy and its tagging lists.
pub(crate) fn before_retire() -> bool {
    latency::stop() && before_resize()
}

fn destroy(api: &Api, r: &mut Running) -> bool {
    // SAFETY: no active latency lease, no application proxy references, and
    // the initialization queue has completed. XeLL outlives XeFG destruction.
    unsafe {
        if !r.fg.is_null() {
            if (api.destroy)(r.fg) != SUCCESS { return false; }
            unregister_extra_pacing(r.fg);
            r.fg = null_mut();
        }
        if !r.xell.is_null() {
            if (api.xell_destroy)(r.xell) != SUCCESS { return false; }
            r.xell = null_mut();
        }
    }
    true
}

/// Called only after the host drops the proxy, following before_retire().
pub(crate) fn retired() {
    if !presents() { return; }
    ACTIVE.store(false, Relaxed);
    SHOWN_EACH.store(0, Relaxed);
    let mut running = held();
    if let Some(r) = running.as_mut() && let Some(api) = api() {
        if destroy(api, r) { *running = None; }
        else { tracing::warn!("XeSS: context destruction refused; retaining its owners until process exit"); }
    }
}

fn unregister_extra_pacing(context: Handle) {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    let Some(dir) = std::env::var_os("LARP_XESS_PATH") else { return };
    let path = std::path::PathBuf::from(dir).join("larp_xess_mfg.dll");
    let path: Vec<u16> = path.as_os_str().to_string_lossy().encode_utf16().chain([0]).collect();
    // SAFETY: the loaded helper is pinned; unregister only compares this old
    // context address after SDK teardown, without dereferencing it.
    unsafe {
        let module = GetModuleHandleW(path.as_ptr());
        if let Some(entry) = GetProcAddress(module, c"LarpXeMfgUnregisterPacing".as_ptr().cast()) {
            let unregister: unsafe extern "C" fn(Handle) = std::mem::transmute(entry);
            unregister(context);
        }
    }
}

fn flat(m: [[f32; 4]; 4]) -> [f32; 16] {
    let mut out = [0.0; 16];
    for (i, row) in m.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(row);
    }
    out
}

/// Tags the frame about to be presented, on `list` (the one that copies it into the back buffer): its depth and
/// motion vectors, `hudless` (the picture before the interface planes, in `hudless_state`, `size`) and constants.
/// Without inputs (no dispatch of the layer's upscaler this frame) generation pauses.
pub(crate) fn tag(host_list: &crate::host::HostList, hudless: &ID3D12Resource, hudless_state: D3D12_RESOURCE_STATES, size: [u32; 2]) {
    if !presents() { return; }
    let game_id = latency::prepare_present();
    let list = &host_list.list;
    let mut running = held();
    let Some(r) = running.as_mut() else { return };
    let Some(api) = api() else { return };
    if let Some(id) = game_id { r.id = id; }
    let id = r.id;
    if game_id.is_none() { sleep(api, r); }
    // SAFETY: a live XeLL context; markers of the frame's id.
    if game_id.is_none() { unsafe {
        for marker in [XELL_SIMULATION_START, XELL_SIMULATION_END, XELL_RENDERSUBMIT_START] {
            (api.xell_marker)(r.xell, id, marker);
        }
    } }
    r.tagged = false;
    if !apply_requested(api, r, asked()) {
        // A later re-enable must not pick up an input left over from before
        // the off switch. Taking it also advances the camera history.
        drop(crate::dlssfg::take_for_xefg());
        return;
    }
    let Some(mut input) = crate::dlssfg::take_for_xefg() else {
        r.meter.untagged += 1;
        set_enabled(api, r, false);
        return;
    };
    let want = (if input.depth_inverted { INIT_INVERTED_DEPTH } else { 0 })
        | (if input.vectors_jittered { INIT_JITTERED_MV } else { 0 })
        | (if input.vectors_at_output { INIT_HIGH_RES_MV } else { 0 });
    if want != r.flags {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::warn!(made = r.flags, frame = want, "XeSS frame generation: the frame's motion vectors or depth are of another kind; presented as they are (said once)");
        }
        set_enabled(api, r, false);
        return;
    }
    let tag = |kind: u32, res: &ID3D12Resource, size: [u32; 2], state: D3D12_RESOURCE_STATES| ResourceData {
        kind,
        validity: RV_ONLY_NOW,
        base: [0, 0],
        size,
        resource: res.as_raw(),
        incoming_state: state.0,
    };
    let rest = crate::dlssfg::XEFG_INPUT_STATE;
    let Some((view, projection)) = input.camera.map(|(v, p)| (flat(v), flat(p))) else {
        r.meter.untagged += 1;
        set_enabled(api, r, false);
        return;
    };
    let mut constants = FrameConstants {
        view,
        projection,
        jitter: input.jitter,
        motion_scale: input.vectors_scale,
        reset_history: u32::from(input.reset || !r.enabled),
        frame_render_time: 0.0,
    };
    if r.enabled && let Some(matrix) = input.motion_correction {
        match motion::record(host_list, &input.vectors, input.vectors_size, input.vectors_scale, matrix) {
            Ok(vectors) => {
                input.vectors = vectors;
                constants.motion_scale = [1.0, 1.0];
                static SAID: AtomicBool = AtomicBool::new(false);
                if !SAID.swap(true, Relaxed) {
                    tracing::info!("XeSS motion vectors: restored previous camera rotation");
                }
            }
            Err(e) => {
                static SAID: AtomicBool = AtomicBool::new(false);
                if !SAID.swap(true, Relaxed) {
                    tracing::warn!(error=%e, "XeSS motion correction unavailable; using title vectors (said once)");
                }
            }
        }
    }
    let raw = list.as_raw();
    // SAFETY: a live context and an open list; the resources live until the list has run (the frame's copies are
    // kept by the next frame's dispatch only after this present).
    let code = unsafe {
        let mut code = (api.tag_resource)(r.fg, raw, id, &tag(RES_DEPTH, &input.depth, input.vectors_size, rest));
        if code == SUCCESS {
            code = (api.tag_resource)(r.fg, raw, id, &tag(RES_MOTION_VECTOR, &input.vectors, input.vectors_size, rest));
        }
        if code == SUCCESS {
            code = (api.tag_resource)(r.fg, raw, id, &tag(RES_HUDLESS_COLOR, hudless, size, hudless_state));
        }
        if code == SUCCESS {
            code = (api.tag_constants)(r.fg, id, &constants);
        }
        code
    };
    host_list.hold(Box::new(input));
    if code != SUCCESS {
        static SAID: AtomicBool = AtomicBool::new(false);
        if !SAID.swap(true, Relaxed) {
            tracing::warn!(code, "XeSS frame generation: a frame could not be tagged; presented as it is (said once)");
        }
        set_enabled(api, r, false);
        return;
    }
    r.tagged = true;
    set_enabled(api, r, true);
}

/// XeLL's wait before the frame of `r.id`, once per id: the first XeLL call with a new id while latency reduction is on.
fn sleep(api: &Api, r: &mut Running) {
    if r.slept != Some(r.id) {
        let started = std::time::Instant::now();
        // SAFETY: a live XeLL context.
        unsafe { (api.xell_sleep)(r.xell, r.id) };
        let ms = started.elapsed().as_secs_f32() * 1000.0;
        r.meter.sleep_ms += f64::from(ms);
        r.meter.sleep_longest_ms = r.meter.sleep_longest_ms.max(ms);
        r.slept = Some(r.id);
    }
}

/// Applied only on the presenting thread, before tagging this frame. The UI
/// writes the request atomically; it never calls into the SDK from its thread.
fn apply_requested(api: &Api, r: &mut Running, requested: u32) -> bool {
    if requested == 0 {
        r.refused = None;
        set_enabled(api, r, false);
        return false;
    }
    let wanted = requested.saturating_sub(1).clamp(1, r.maximum);
    if r.refused.is_some_and(|(count, _)| count == wanted) { return false; }
    if r.interpolated != wanted || r.refused.is_some() {
        if !set_enabled(api, r, false) { return false; }
        // SAFETY: a live, disabled context, before the current present.
        let result = unsafe { (api.set_interpolated)(r.fg, wanted) };
        if result != SUCCESS {
            r.refused = Some((wanted, result));
            tracing::warn!(result, requested, "XeSS frame generation: F10 multiplier rejected");
            return false;
        }
        r.interpolated = wanted;
        r.refused = None;
        tracing::info!(multiplier = wanted + 1, "XeSS frame generation: F10 multiplier applied");
    }
    true
}

fn set_enabled(api: &Api, r: &mut Running, on: bool) -> bool {
    if r.enabled != on {
        // SAFETY: a live context.
        let result = unsafe { (api.set_enabled)(r.fg, u32::from(on)) };
        if result != SUCCESS {
            tracing::warn!(result, on, "XeSS frame generation: enable state rejected");
            SHOWN_EACH.store(0, Relaxed);
            return false;
        }
        r.enabled = on;
        tracing::info!(enabled = on, "XeSS frame generation: enable state applied");
        if !on {
            r.meter.pauses += 1;
            SHOWN_EACH.store(0, Relaxed);
        }
    }
    true
}

/// Right before the present call: the frame's id handed to the swap chain.
pub(crate) fn before_present() {
    if !presents() { return; }
    let game_id = latency::prepare_present();
    let mut running = held();
    // Not running: nothing to load (the loader's "not loaded" line is for a run that asked).
    let Some(r) = running.as_mut() else { return };
    let Some(api) = api() else { return };
    // SAFETY: live contexts.
    unsafe {
        if let Some(id) = game_id { r.id = id; }
        if game_id.is_none() { (api.xell_marker)(r.xell, r.id, XELL_RENDERSUBMIT_END); }
        (api.set_present_id)(r.fg, r.id);
        if game_id.is_some() { latency::present_start(); }
        else { (api.xell_marker)(r.xell, r.id, XELL_PRESENT_START); }
    }
}

/// Right after the present call: what the present showed.
pub(crate) fn after_present() {
    if !presents() { return; }
    let game_timing = latency::owns_sleep();
    if game_timing { latency::present_end(); }
    let mut running = held();
    let Some(r) = running.as_mut() else { return };
    let Some(api) = api() else { return };
    let mut status = PresentStatus::default();
    // SAFETY: live contexts and room for the answer.
    unsafe {
        if !game_timing { (api.xell_marker)(r.xell, r.id, XELL_PRESENT_END); }
        (api.last_status)(r.fg, &mut status);
    }
    if !game_timing { r.id = r.id.wrapping_add(1); }
    r.meter.presented(status.frames_presented);
    // The next frame starts here on the presenting thread: XeLL's wait for it.
    if !game_timing { sleep(api, r); }
    if r.enabled && status.frame_gen_result < 0 {
        tracing::warn!(result = status.frame_gen_result, "XeSS frame generation: generating failed; paused for this frame");
        set_enabled(api, r, false);
        return;
    }
    if status.frames_presented <= 1 { SHOWN_EACH.store(0, Relaxed); }
    if status.frames_presented > 1 {
        if GENERATED.fetch_add(u64::from(status.frames_presented - 1), Relaxed) == 0 {
            tracing::info!(shown = status.frames_presented, "XeSS frame generation: generating");
        }
        SHOWN_EACH.store(status.frames_presented, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn settings_counts_preserve_off_and_cap_to_supported_xess_multipliers() {
        assert_eq!(super::requested_multiplier(0), 0);
        assert_eq!(super::requested_multiplier(1), 2);
        assert_eq!(super::requested_multiplier(2), 3);
        assert_eq!(super::requested_multiplier(3), 4);
        assert_eq!(super::requested_multiplier(5), 4);
    }

    #[test]
    #[ignore = "requires installed XeSS/XeLL/MFG on Windows AMD and its own test process"]
    fn real_proxy_resizes_and_retires_before_context_recreation() {
        use super::*;
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        use windows::Win32::Graphics::Direct3D12::{D3D12CreateDevice, D3D12_COMMAND_QUEUE_DESC};
        use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
        use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS,
            DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT};
        use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_OVERLAPPEDWINDOW};
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: SDK object creation and a hidden built-in window class. No game is loaded.
        unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device) }.unwrap();
        let device = device.unwrap();
        let queue: ID3D12CommandQueue = unsafe { device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()) }.unwrap();
        let factory: IDXGIFactory2 = unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) }.unwrap();
        let window = unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), windows::core::w!("STATIC"),
            windows::core::w!("XeSS lifecycle check"), WS_OVERLAPPEDWINDOW,
            0, 0, 512, 288, None, None, None, None) }.unwrap();
        crate::dlssfg::ask_generator(Some(5));
        crate::dlssfg::ask(3);
        for _ in 0..3 {
            let desc = DXGI_SWAP_CHAIN_DESC1 { Width: 512, Height: 288, Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 3, SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD, ..Default::default() };
            let chain = swap_chain(&factory, &device, &queue, window, &desc, true).unwrap();
            assert!(presents());
            let wait = |step: fn() -> bool| {
                let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
                while !step() { assert!(std::time::Instant::now() < until, "SDK queue did not retire"); }
            };
            wait(before_resize);
            unsafe { chain.ResizeBuffers(3, 640, 360, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SWAP_CHAIN_FLAG(0)) }.unwrap();
            wait(before_retire);
            drop(chain);
            retired();
            assert!(!presents());
            assert!(held().is_none(), "SDK contexts were not destroyed");
        }
        unsafe { DestroyWindow(window) }.unwrap();
        println!("Three native XeSS proxy create/resize/retire cycles completed");
    }

}
