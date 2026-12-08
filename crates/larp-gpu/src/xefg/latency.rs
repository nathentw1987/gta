//! XeLL markers and pre-input sleep at the title's real frame hand-offs.
//! Sleep never holds the timeline or presenter lock: an earlier frame must
//! remain free to submit/present while XeLL delays the update thread.
use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::{Arc, Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

type Sleep = unsafe extern "C" fn(*mut c_void, u32) -> i32;
type Marker = unsafe extern "C" fn(*mut c_void, u32, u32) -> i32;

struct Session {
    // Retirement waits for every cloned Session before destroying this context.
    context: usize,
    sleep: Sleep,
    marker: Marker,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Frame { id: u32, simulated: bool }

#[derive(Default)]
struct Timeline {
    next: u32,
    tick: Option<Frame>,
    flipped: Option<u32>,
    built: Option<Frame>,
    posted: VecDeque<Option<Frame>>,
    current: Option<Frame>,
    presenting: Option<Frame>,
    abandoned: u64,
}

impl Timeline {
    fn number(&mut self, simulated: bool) -> Frame {
        self.next = self.next.wrapping_add(1);
        Frame { id: self.next, simulated }
    }
    fn built(&mut self) {
        if let Some(frame) = self.tick && self.flipped != Some(frame.id) {
            self.flipped = Some(frame.id);
            self.abandoned += u64::from(self.built.replace(frame).is_some());
        }
    }
    fn posted(&mut self, token: u64) -> Option<Frame> {
        let frame = self.built.take();
        if token != 0 {
            self.abandoned += u64::from(frame.is_some());
            return None;
        }
        // A loading frame occupies its real place in the origin queue.
        self.posted.push_back(frame);
        while self.posted.len() > 4 { self.posted.pop_front(); self.abandoned += 1; }
        frame
    }
    fn submit(&mut self) {
        self.abandoned += u64::from(self.current.is_some());
        self.current = self.posted.pop_front().flatten();
    }
    fn take_present(&mut self) -> Option<Frame> {
        // IDs increase at Sleep, not necessarily at Present: loading can
        // interleave with a tick already in flight. XeSS uses unique IDs to
        // look up inputs. Renumbering would detach the real simulation.
        self.current.take()
    }
}

struct Meter {
    start: Instant,
    ticks: u64,
    render_starts: u64,
    matched: u64,
    fallback: u64,
    sleep_us: u64,
    max_sleep_us: u64,
    fallback_sleep_us: u64,
    refused: u64,
}
impl Default for Meter {
    fn default() -> Self {
        Self { start: Instant::now(), ticks: 0, render_starts: 0, matched: 0,
            fallback: 0, sleep_us: 0, max_sleep_us: 0, fallback_sleep_us: 0, refused: 0 }
    }
}

#[derive(Default)]
struct State { session: Option<Arc<Session>>, timeline: Timeline, meter: Meter }
static STATE: OnceLock<Mutex<State>> = OnceLock::new();
// Serialize creation/Sleep of new IDs only, never the markers for older IDs.
static LIVE: AtomicBool = AtomicBool::new(false);
static BEGIN: Mutex<()> = Mutex::new(());

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.get_or_init(Mutex::default).lock().unwrap_or_else(|e| e.into_inner())
}

pub(super) fn install(context: *mut c_void, sleep: Sleep, marker: Marker) {
    let mut s = state();
    *s = State { session: Some(Arc::new(Session { context: context as usize, sleep, marker })), ..State::default() };
    LIVE.store(true, Ordering::Release);
    tracing::info!("XeLL game timing: sleep before input; real simulation/render/present markers");
}

pub(crate) fn owns_sleep() -> bool { LIVE.load(Ordering::Acquire) }

fn session() -> Option<Arc<Session>> {
    if !owns_sleep() { return None; }
    let s = state();
    owns_sleep().then(|| s.session.clone()).flatten()
}

/// Stop accepting new calls, then let in-flight Sleep/markers finish without
/// blocking the presenter thread. The host retries retirement on its next frame.
pub(super) fn stop() -> bool {
    LIVE.store(false, Ordering::Release);
    let mut s = state();
    detach_idle(&mut s.session)
}

fn detach_idle<T>(slot: &mut Option<Arc<T>>) -> bool {
    if slot.as_ref().is_some_and(|s| Arc::strong_count(s) != 1) { return false; }
    *slot = None;
    true
}

fn accepted(code: i32) {
    if code != super::SUCCESS {
        state().meter.refused += 1;
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| tracing::warn!(code, "XeLL game timing: SDK call refused; inspect periodic error count"));
    }
}

fn mark(session: &Session, frame: Frame, kind: u32) {
    // SAFETY: a leased XeLL context and a frame whose one Sleep
    // has returned. The marker enum and function ABI are from xell.h.
    accepted(unsafe { (session.marker)(session.context as *mut c_void, frame.id, kind) });
}

fn begin(session: &Session, simulated: bool) -> Frame {
    let _one = BEGIN.lock().unwrap_or_else(|e| e.into_inner());
    let frame = state().timeline.number(simulated);
    let began = Instant::now();
    // SAFETY: as above. No timeline or present lock held during SDK sleep.
    accepted(unsafe { (session.sleep)(session.context as *mut c_void, frame.id) });
    let us = began.elapsed().as_micros() as u64;
    {
        let mut s = state();
        if simulated {
            s.meter.sleep_us += us;
            s.meter.max_sleep_us = s.meter.max_sleep_us.max(us);
            s.meter.ticks += 1;
        } else {
            s.meter.fallback += 1;
            s.meter.fallback_sleep_us += us;
        }
    }
    mark(session, frame, super::XELL_SIMULATION_START);
    frame
}

pub(crate) fn tick_begin() {
    let Some(session) = session() else { return };
    let frame = begin(&session, true);
    let mut s = state();
    if s.session.as_ref().is_some_and(|live| Arc::ptr_eq(live, &session)) {
        s.timeline.tick = Some(frame);
    }
}
pub(crate) fn tick_end() {
    let Some(session) = session() else { return };
    let frame = state().timeline.tick.take();
    if let Some(frame) = frame { mark(&session, frame, super::XELL_SIMULATION_END); }
}
pub(crate) fn built() {
    if owns_sleep() { state().timeline.built(); }
}
pub(crate) fn posted(token: u64) {
    let Some(session) = session() else { return };
    let frame = state().timeline.posted(token);
    if let Some(frame) = frame {
        // This hook runs before the render thread posts the origin item.
        mark(&session, frame, super::XELL_RENDERSUBMIT_START);
        state().meter.render_starts += 1;
    }
}
pub(crate) fn submit() {
    if owns_sleep() { state().timeline.submit(); }
}

/// The presenting thread adopts the ID that followed this frame's token.
/// Loading/repeated frames have no game tick: give those a fresh ID and
/// distinguish their fallback markers from matched simulation in the log.
pub(super) fn prepare_present() -> Option<u32> {
    let session = session()?;
    let frame = {
        let mut s = state();
        if let Some(frame) = s.timeline.presenting { return Some(frame.id); }
        s.timeline.take_present()
    };
    let frame = frame.unwrap_or_else(|| {
        let frame = begin(&session, false);
        mark(&session, frame, super::XELL_SIMULATION_END);
        mark(&session, frame, super::XELL_RENDERSUBMIT_START);
        frame
    });
    let mut s = state();
    s.meter.matched += u64::from(frame.simulated);
    s.timeline.presenting = Some(frame);
    Some(frame.id)
}

pub(super) fn present_start() {
    let Some(session) = session() else { return };
    let frame = state().timeline.presenting;
    if let Some(frame) = frame {
        mark(&session, frame, super::XELL_RENDERSUBMIT_END);
        mark(&session, frame, super::XELL_PRESENT_START);
    }
}

pub(super) fn present_end() {
    let Some(session) = session() else { return };
    let frame = state().timeline.presenting.take();
    if let Some(frame) = frame { mark(&session, frame, super::XELL_PRESENT_END); }
    let report = {
        let mut s = state();
        if s.meter.start.elapsed().as_secs() < 5 { return; }
        let abandoned = std::mem::take(&mut s.timeline.abandoned);
        (std::mem::take(&mut s.meter), abandoned)
    };
    let (m, abandoned) = report;
    tracing::info!("XeLL game timing: {} real ticks, {} render starts, {} matched presents, {} loading/repeat fallbacks; pre-input sleep mean {:.2} ms, max {:.2} ms; fallback sleep mean {:.2} ms; {} refused calls, {} abandoned",
        m.ticks, m.render_starts, m.matched, m.fallback,
        m.sleep_us as f64 / 1000.0 / m.ticks.max(1) as f64,
        m.max_sleep_us as f64 / 1000.0, m.fallback_sleep_us as f64 / 1000.0 / m.fallback.max(1) as f64,
        m.refused, abandoned);
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tick(t: &mut Timeline) -> Frame {
        let f = t.number(true); t.tick = Some(f); t.built(); t.built(); t.tick = None; f
    }
    #[test]
    fn interleaved_ticks_keep_their_own_present_ids() {
        let mut t = Timeline::default();
        let a = tick(&mut t); assert_eq!(t.posted(0), Some(a));
        let b = tick(&mut t); assert_eq!(t.posted(0), Some(b));
        t.submit(); assert_eq!(t.take_present(), Some(a));
        t.submit(); assert_eq!(t.take_present(), Some(b));
        assert_eq!(t.abandoned, 0);
    }
    #[test]
    fn loading_placeholders_and_repeated_tokens_never_steal_a_game_frame() {
        let mut t = Timeline::default();
        t.posted(0);
        let a = tick(&mut t); t.posted(0);
        t.submit(); assert_eq!(t.take_present(), None);
        t.submit(); assert_eq!(t.take_present(), Some(a));
        tick(&mut t); assert_eq!(t.posted(7), None);
        t.submit(); assert_eq!(t.take_present(), None);
        assert_eq!(t.abandoned, 1);
    }
    #[test]
    fn missing_origins_are_bounded_and_loading_does_not_renumber_queued_ticks() {
        let mut t = Timeline::default();
        for _ in 0..10 { tick(&mut t); t.posted(0); }
        assert_eq!(t.posted.len(), 4); assert_eq!(t.abandoned, 6);
        let loading = t.number(false);
        t.submit(); assert_eq!(t.take_present().unwrap().id, loading.id - 4);
        let f = tick(&mut t); t.posted.clear(); t.posted(0); t.submit();
        assert_eq!(t.take_present(), Some(f));
    }
    #[test]
    fn retirement_waits_for_sleep_and_marker_leases() {
        let owner = Arc::new(());
        let mut slot = Some(owner.clone());
        assert!(!detach_idle(&mut slot));
        assert!(slot.is_some());
        drop(owner);
        assert!(detach_idle(&mut slot));
        assert!(slot.is_none());
        assert!(detach_idle(&mut slot));
    }

    #[test]
    fn sdk_id_wrap_preserves_forward_order() {
        let mut t = Timeline { next: u32::MAX, ..Timeline::default() };
        let f = tick(&mut t); assert_eq!(f.id, 0); t.posted(0); t.submit();
        assert_eq!(t.take_present(), Some(f));
    }

    #[test]
    fn sleep_releases_timeline_and_presenter_locks() {
        unsafe extern "C" fn sleep(_: *mut c_void, _: u32) -> i32 {
            let timeline = STATE.get().unwrap().try_lock();
            let presenter = super::super::RUNNING.try_lock();
            if timeline.is_ok() && presenter.is_ok() { 0 } else { -1 }
        }
        unsafe extern "C" fn marker(_: *mut c_void, _: u32, _: u32) -> i32 { 0 }
        let before = state().meter.refused;
        begin(&Session { context: 0, sleep, marker }, true);
        assert_eq!(state().meter.refused, before);
    }

    // Deliberately separate from the normal suite. The process loads the
    // installed SDK and tests these exact hooks, with no game or GPU draws.
    #[test]
    #[ignore = "requires installed XeLL and its own test process"]
    fn real_xell_accepts_game_hooks_on_separate_threads() {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        use windows::Win32::Graphics::Direct3D12::{D3D12CreateDevice, ID3D12Device};
        use windows::core::Interface;
        let api = super::super::api().expect("installed XeSS/XeLL API");
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: supported D3D12 entry point with room for a COM reference.
        unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device) }.unwrap();
        let device = device.unwrap();
        let mut context = std::ptr::null_mut();
        unsafe {
            assert_eq!((api.xell_create)(device.as_raw(), &mut context), 0);
            assert_eq!((api.xell_sleep_mode)(context, &super::super::SleepParams { minimum_interval_us: 0, bits: 1 }), 0);
        }
        install(context, api.xell_sleep, api.xell_marker);
        let (send, recv) = std::sync::mpsc::sync_channel::<u32>(0);
        let (done, completed) = std::sync::mpsc::sync_channel::<()>(0);
        let render = std::thread::spawn(move || {
            for id in recv {
                posted(0); submit();
                assert_eq!(prepare_present(), Some(id));
                assert_eq!(prepare_present(), Some(id)); // tags do not sleep twice
                present_start();
                std::thread::sleep(std::time::Duration::from_millis(1));
                present_end();
                done.send(()).unwrap();
            }
        });
        for _ in 0..32 {
            tick_begin();
            let id = state().timeline.tick.unwrap().id;
            std::thread::sleep(std::time::Duration::from_millis(1));
            built(); tick_end();
            send.send(id).unwrap();
            completed.recv().unwrap();
        }
        drop(send); render.join().unwrap();
        {
            let s = state();
            assert_eq!(s.meter.refused, 0);
            assert_eq!(s.meter.ticks, 32);
            assert_eq!(s.meter.render_starts, 32);
            assert_eq!(s.meter.matched, 32);
            assert_eq!(s.meter.fallback, 0);
        }
        // A loading origin can precede a game frame whose Sleep already
        // happened. Its later-created ID must not steal that tick's markers.
        posted(0);
        tick_begin();
        let queued_id = state().timeline.tick.unwrap().id;
        built(); tick_end(); posted(0);
        submit();
        let loading_id = prepare_present().unwrap();
        assert!(loading_id > queued_id);
        present_start(); present_end();
        submit(); assert_eq!(prepare_present(), Some(queued_id));
        present_start(); present_end();
        assert_eq!(state().meter.refused, 0);
        assert_eq!(state().meter.fallback, 1);
        assert_eq!(state().meter.matched, 33);
        #[repr(C)]
        #[derive(Default, Clone, Copy)]
        struct Report { id: u32, sim_start: u64, sim_end: u64, submit_start: u64, submit_end: u64,
            present_start: u64, present_end: u64, reserved: [u64; 5] }
        assert_eq!(size_of::<Report>(), 96);
        let dir = std::path::PathBuf::from(std::env::var_os("LARP_XESS_PATH").unwrap());
        let path: Vec<_> = dir.join("libxell.dll").as_os_str().to_string_lossy().encode_utf16().chain(Some(0)).collect();
        use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
        let mut reports = [Report::default(); 64];
        // SAFETY: same loaded XeLL module; signature and 64-entry output ABI
        // are from xell.h. No context is destroyed until the calls finish.
        unsafe {
            let module = GetModuleHandleW(path.as_ptr());
            let get = GetProcAddress(module, c"xellGetFramesReports".as_ptr().cast()).unwrap();
            let get: unsafe extern "C" fn(*mut c_void, *mut Report) -> i32 = std::mem::transmute(get);
            assert_eq!(get(context, reports.as_mut_ptr()), 0);
        }
        let valid = reports.iter().filter(|r| r.sim_start != 0 && r.sim_end > r.sim_start
            && r.submit_start >= r.sim_start && r.submit_end >= r.submit_start
            && r.present_start >= r.submit_end && r.present_end > r.present_start).count();
        println!("Real XeLL: 32 simulation/render pairs across two threads, then a loading/game ID interleave; 0 refused calls; {valid} timestamp reports complete");
        assert!(valid >= 28, "SDK did not retain the real phase markers");
        LIVE.store(false, Ordering::Release);
        state().session = None;
        unsafe { assert_eq!((api.xell_destroy)(context), 0); }
    }
}
