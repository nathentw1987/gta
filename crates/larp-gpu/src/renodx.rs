//! True HDR tonemapping & LUT replacement for the title (`renodx` F10 setting).
//!
//! Portions of the tonemapping and perceptual color math (`daniele.hlsl`, `reno_drt.hlsl`,
//! `color/oklab.hlsl`) are derived from RenoDX (`clshortfuse/renodx`):
//!
//! > MIT License
//! > Copyright (c) clshortfuse / RenoDX
//! > Permission is hereby granted, free of charge, to any person obtaining a copy
//! > of this software and associated documentation files (the "Software"), to deal
//! > in the Software without restriction, including without limitation the rights
//! > to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
//! > copies of the Software, and to permit persons to whom the Software is
//! > furnished to do so, subject to the following conditions:
//! > The above copyright notice and this permission notice shall be included in all
//! > copies or substantial portions of the Software.
//!
//! How it works:
//! 1. Intercepts `postfx_aces:CS_BakeACESWithGamutCompressTonemapOnlyLUT_QuasiLogShaper`,
//!    backs up the title's original 3D LUT so `off` (or leaving HDR) restores it
//!    bit-for-bit, and bakes RenoDRT (Daniele luminance curve + OkLab hue preservation +
//!    vanilla ACES chroma) into the 3D LUT in linear Rec.709 -> AP1 nits matching the
//!    title's Quasi-Log shaper.
//! 2. Syncs the 3D LUT before `PS_BlitHDRACES` draws so live F10 slider changes rebake
//!    immediately and disabling RenoDX or HDR restores the original ACES LUT without
//!    touching the title's blit shader, viewport, or scissor state.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

use crate::barriers::{
    ACCESS_COPY_DEST, ACCESS_COPY_SOURCE, ACCESS_UNORDERED_ACCESS, LAYOUT_SHADER_RESOURCE,
    LAYOUT_UNORDERED_ACCESS, around, record_textures, uav_texture_barrier,
};
use crate::host::{HostList, host, transition};
use crate::object::This;

/// Shaders intercepted by the RenoDX HDR pipeline.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Role {
    BakeAcesLut,
    BlitHdrAces,
}

/// Tags known HDR shaders of the title by the debug container name.
pub(crate) fn role(stage: &str, container: &[u8]) -> Option<Role> {
    let has = |needle: &[u8]| container.windows(needle.len()).any(|w| w == needle);
    match stage {
        "compute" if has(b"CS_BakeACESWithGamutCompressTonemapOnlyLUT_QuasiLogShaper") => {
            Some(Role::BakeAcesLut)
        }
        "pixel" if has(b"PS_BlitHDRACES") => Some(Role::BlitHdrAces),
        _ => None,
    }
}

/// Active HDR tonemapper mode.
#[repr(u32)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Mode {
    Off = 0,
    RenoDrt = 1,
}

impl Mode {
    fn from_u32(v: u32) -> Self {
        match v {
            1 => Self::RenoDrt,
            _ => Self::Off,
        }
    }
}

struct LiveConfig {
    mode: AtomicU32,
    /// `0.0` = `auto` (follow display peak from `crate::hdr::max_nits()`).
    peak: AtomicU32,
    /// `0.0` = `auto` (follow `crate::hdr::paper_white()`).
    paper_white: AtomicU32,
}

static CONFIG: OnceLock<LiveConfig> = OnceLock::new();
static CONFIG_GEN: AtomicU64 = AtomicU64::new(1);
static HAS_LUT: AtomicBool = AtomicBool::new(false);

fn config() -> &'static LiveConfig {
    CONFIG.get_or_init(|| LiveConfig {
        mode: AtomicU32::new(Mode::Off as u32),
        peak: AtomicU32::new(0.0f32.to_bits()),
        paper_white: AtomicU32::new(0.0f32.to_bits()),
    })
}

pub(crate) fn mode() -> Mode {
    Mode::from_u32(config().mode.load(Ordering::Relaxed))
}

pub(crate) fn is_active() -> bool {
    mode() != Mode::Off
}

pub(crate) fn needs_lut_sync() -> bool {
    HAS_LUT.load(Ordering::Relaxed)
}

fn peak_nits() -> f32 {
    let raw = f32::from_bits(config().peak.load(Ordering::Relaxed));
    if raw > 0.0 { raw } else { crate::hdr::max_nits() }
}

fn paper_white_nits() -> f32 {
    let raw = f32::from_bits(config().paper_white.load(Ordering::Relaxed));
    if raw > 0.0 { raw } else { crate::hdr::paper_white() }
}

fn apply_paper_white(c: &LiveConfig, cur_mode: Mode) {
    if cur_mode == Mode::Off {
        crate::hdr::reset_paper_white();
        return;
    }
    let pw = f32::from_bits(c.paper_white.load(Ordering::Relaxed));
    if pw > 0.0 {
        crate::hdr::set_paper_white(pw);
    } else {
        crate::hdr::reset_paper_white();
    }
}

fn bump(cell: &AtomicU32, val: f32) {
    cell.store(val.to_bits(), Ordering::Relaxed);
    CONFIG_GEN.fetch_add(1, Ordering::Relaxed);
}

pub fn ask_mode(mode_val: Option<u32>) {
    let c = config();
    let next = Mode::from_u32(mode_val.unwrap_or(0));
    c.mode.store(next as u32, Ordering::Relaxed);
    apply_paper_white(c, next);
    CONFIG_GEN.fetch_add(1, Ordering::Relaxed);
}

pub fn ask_peak(nits: f64) {
    let val = if nits.is_finite() && nits > 0.0 {
        (nits as f32).clamp(200.0, 10_000.0)
    } else {
        0.0
    };
    bump(&config().peak, val);
}

pub fn ask_paper_white(nits: Option<f64>) {
    let c = config();
    let val = match nits {
        Some(v) if v.is_finite() && v > 0.0 => (v as f32).clamp(80.0, 500.0),
        _ => 0.0,
    };
    bump(&c.paper_white, val);
    apply_paper_white(c, mode());
}

pub fn status() -> String {
    match mode() {
        Mode::Off => "Off (stock ACES LUT).".to_owned(),
        Mode::RenoDrt => {
            let hdr = if crate::hdr::hdr_active() { "HDR10 active" } else { "waiting for HDR10" };
            let lut = if HAS_LUT.load(Ordering::Relaxed) {
                "LUT hooked"
            } else {
                "waiting for world LUT"
            };
            format!("RenoDRT, peak {:.0} nits, {hdr}, {lut}.", peak_nits())
        }
    }
}

const LUT_NORM_CAP_NITS: f32 = 4000.0;

fn is_unorm_format(fmt: DXGI_FORMAT) -> bool {
    matches!(
        fmt,
        DXGI_FORMAT_R8G8B8A8_UNORM
            | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB
            | DXGI_FORMAT_B8G8R8A8_UNORM
            | DXGI_FORMAT_R10G10B10A2_UNORM
            | DXGI_FORMAT_R16G16B16A16_UNORM
    )
}

const BAKE_HLSL: &str = r#"
#define RS "RootConstants(num32BitConstants=8, b0), DescriptorTable(UAV(u0), SRV(t0))"
cbuffer Params : register(b0) {
    uint width; uint height; uint depth; uint pad0;
    float peak_nits; float paper_white; float lut_scale; float pad1;
};
RWTexture3D<float4> lut_out : register(u0);
// The title's own ACES LUT (its backup), same size, format and coordinates as lut_out.
Texture3D<float4> lut_vanilla : register(t0);

static const float3 LUMA_709 = float3(0.2126, 0.7152, 0.0722);
static const float3x3 BT709_TO_AP1 = {
    0.6130974, 0.3395231, 0.0473795,
    0.0701937, 0.9163539, 0.0134524,
    0.0206156, 0.1095698, 0.8698146,
};
static const float3x3 AP1_TO_BT709 = {
     1.7050510, -0.6217920, -0.0832590,
    -0.1302564,  1.1408047, -0.0105483,
    -0.0240034, -0.1289690,  1.1529724,
};
static const float3x3 BT709_2_OKLABLMS = {
    0.4122214708, 0.5363325363, 0.0514459929,
    0.2119034982, 0.6806995451, 0.1073969566,
    0.0883024619, 0.2817188376, 0.6299787005,
};
static const float3x3 OKLABLMS_2_OKLAB = {
    0.2104542553,  0.7936177850, -0.0040720468,
    1.9779984951, -2.4285922050,  0.4505937099,
    0.0259040371,  0.7827717662, -0.8086757660,
};
static const float3x3 OKLAB_2_OKLABLMS = {
    1.0,  0.3963377774,  0.2158037573,
    1.0, -0.1055613458, -0.0638541728,
    1.0, -0.0894841775, -1.2914855480,
};
static const float3x3 OKLABLMS_2_BT709 = {
     4.0767416621, -3.3077115913,  0.2309699292,
    -1.2684380046,  2.6097574011, -0.3413193965,
    -0.0041960863, -0.7034186147,  1.7076147010,
};

float3 sgn_cbrt(float3 v) {
    float3 sgn = float3(v.x < 0.0 ? -1.0 : 1.0, v.y < 0.0 ? -1.0 : 1.0, v.z < 0.0 ? -1.0 : 1.0);
    return sgn * pow(abs(v), 1.0 / 3.0);
}

float3 bt709_to_oklab(float3 bt709) {
    float3 lms = sgn_cbrt(mul(BT709_2_OKLABLMS, bt709));
    return mul(OKLABLMS_2_OKLAB, lms);
}

float3 oklab_to_bt709(float3 oklab) {
    float3 lms = mul(OKLAB_2_OKLABLMS, oklab);
    lms = lms * lms * lms;
    return mul(OKLABLMS_2_BT709, lms);
}

// clshortfuse/renodx daniele.hlsl (Daniele curve, output normalized to paper_white)
float tm_daniele(float x, float n, float g, float c, float c_d, float t_1) {
    if (x <= 0.0) return 0.0;
    float n_r = 100.0;
    float r_hit_min = 128.0;
    float r_hit_max = 256.0;
    float m_0 = max(n / n_r, 1.05);
    float m_1 = 0.5 * (m_0 + sqrt(m_0 * (m_0 + 4.0 * t_1)));
    float r_hit = r_hit_min + ((r_hit_max - r_hit_min) * (log(m_0) / log(10000.0 / 100.0)));
    float u = pow((r_hit / m_1) / ((r_hit / m_1) + 1.0), g);
    float m = m_1 / max(u, 1e-6);
    float c_t = c_d / n_r;
    float g_ip = 0.5 * (c_t + sqrt(c_t * (c_t + 4.0 * t_1)));
    float p1 = clamp(pow(max(g_ip / m, 1e-7), 1.0 / g), 1e-6, 0.9999);
    float g_ipp2 = -m_1 * p1 / (p1 - 1.0);
    float w_2 = c / max(g_ipp2, 1e-6);
    float s_2 = w_2 * m_1;
    float u_2 = pow((r_hit / m_1) / ((r_hit / m_1) + w_2), g);
    float m_2 = m_1 / max(u_2, 1e-6);
    float ts = pow(x / (x + s_2), g) * m_2;
    return clamp((ts * ts) / max(ts + t_1, 1e-6), 0.0, m_0);
}

[RootSignature(RS)]
[numthreads(8, 8, 4)]
void main(uint3 tid : SV_DispatchThreadID) {
    if (tid.x >= width || tid.y >= height || tid.z >= depth) return;
    float3 denom = float3(max(width, 2u) - 1u, max(height, 2u) - 1u, max(depth, 2u) - 1u);
    float3 u = float3(tid) / denom;
    float3 c = max(0.0, 0.18 * exp2(14.0 * (u - 0.4183773)) - 0.00310498);

    float y_original = dot(c, LUMA_709);
    float peak_ratio = max(peak_nits / max(paper_white, 1.0), 1.05);
    float y_new = tm_daniele(y_original, peak_ratio * 100.0, 1.15, 0.18, 10.0, 0.015);
    float3 mapped = (y_original > 1e-6) ? c * (y_new / y_original) : 0.0;

    // clshortfuse/renodx reno_drt.hlsl OkLab hue preservation + title ACES chroma
    float3 perceptual_new = bt709_to_oklab(mapped);
    float3 perceptual_old = bt709_to_oklab(c);
    float chroma_pre = length(perceptual_new.yz);
    perceptual_new.yz = lerp(perceptual_new.yz, perceptual_old.yz, 0.85);
    float chroma_post = length(perceptual_new.yz);
    if (chroma_post > 1e-6) {
        perceptual_new.yz *= chroma_pre / chroma_post;
    }

    float3 vanilla_ap1 = max(0.0, lut_vanilla.Load(int4(tid, 0)).rgb / max(lut_scale, 1e-9));
    float3 vanilla_lab = bt709_to_oklab(mul(AP1_TO_BT709, vanilla_ap1));
    if (vanilla_lab.x > 1e-6) {
        perceptual_new.yz = vanilla_lab.yz * (perceptual_new.x / vanilla_lab.x);
    }

    float3 graded709 = oklab_to_bt709(perceptual_new);
    float3 ap1 = max(0.0, mul(BT709_TO_AP1, graded709));
    float max_c = max(ap1.r, max(ap1.g, ap1.b));
    if (max_c > peak_ratio) {
        ap1 *= peak_ratio / max_c;
    }
    lut_out[tid] = float4(ap1 * paper_white * lut_scale, 1.0);
}
"#;

struct LutState {
    title_res: This,
    host_res: ID3D12Resource,
    desc: D3D12_RESOURCE_DESC,
    orig_backup: ID3D12Resource,
    uav_heap: ID3D12DescriptorHeap,
    baked_gen: u64,
    lut_scale: f32,
}

// SAFETY: D3D12 COM pointers are free-threaded.
unsafe impl Send for LutState {}

struct BakePass {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
}

struct GpuPasses {
    bake: Option<BakePass>,
    failed: bool,
}

// SAFETY: D3D12 COM pointers are free-threaded.
unsafe impl Send for GpuPasses {}

static LUT: Mutex<Option<LutState>> = Mutex::new(None);
static PASSES: Mutex<GpuPasses> = Mutex::new(GpuPasses {
    bake: None,
    failed: false,
});

fn compile_bake(device: &ID3D12Device) -> Option<BakePass> {
    let code = crate::host::compile(BAKE_HLSL, windows::core::s!("main"), windows::core::s!("cs_5_1")).ok()?;
    // SAFETY: valid compiled DXBC blob containing the root signature.
    unsafe {
        let root: ID3D12RootSignature = device.CreateRootSignature(0, &code).ok()?;
        let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&root),
            CS: D3D12_SHADER_BYTECODE {
                pShaderBytecode: code.as_ptr().cast(),
                BytecodeLength: code.len(),
            },
            ..Default::default()
        };
        let pso = device.CreateComputePipelineState(&desc).ok()?;
        Some(BakePass { root, pso })
    }
}

fn create_lut_backup(device: &ID3D12Device, desc: &D3D12_RESOURCE_DESC) -> Option<ID3D12Resource> {
    let mut backup_desc = *desc;
    backup_desc.Flags &= !D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
    backup_desc.Flags &= !D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET;
    let mut out = None;
    // SAFETY: live device and valid 3D resource desc.
    unsafe {
        device
            .CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                D3D12_HEAP_FLAG_NONE,
                &backup_desc,
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &mut out,
            )
            .ok()?;
    }
    out
}

/// The bake's table: slot 0 the title's LUT as a UAV (written), slot 1 its backup (the
/// title's own ACES result) as an SRV.
fn create_uav_heap(
    device: &ID3D12Device,
    host_res: &ID3D12Resource,
    backup: &ID3D12Resource,
    desc: &D3D12_RESOURCE_DESC,
) -> Option<ID3D12DescriptorHeap> {
    // SAFETY: live device, 3D UAV-capable resource and its same-format 3D backup.
    unsafe {
        let heap: ID3D12DescriptorHeap = device
            .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: 2,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                ..Default::default()
            })
            .ok()?;
        let start = heap.GetCPUDescriptorHandleForHeapStart();
        device.CreateUnorderedAccessView(host_res, None::<&ID3D12Resource>, None, start);
        let srv = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: desc.Format,
            ViewDimension: D3D12_SRV_DIMENSION_TEXTURE3D,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture3D: D3D12_TEX3D_SRV { MostDetailedMip: 0, MipLevels: 1, ..Default::default() },
            },
        };
        let step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
        let second = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: start.ptr + step as usize };
        device.CreateShaderResourceView(backup, Some(&srv), second);
        Some(heap)
    }
}

fn bake_constants(desc: &D3D12_RESOURCE_DESC, lut_scale: f32) -> [u32; 8] {
    [
        desc.Width as u32,
        desc.Height,
        u32::from(desc.DepthOrArraySize),
        0,
        peak_nits().to_bits(),
        paper_white_nits().to_bits(),
        lut_scale.to_bits(),
        0,
    ]
}

fn dispatch_bake(
    list: &HostList,
    bake: &BakePass,
    uav_heap: &ID3D12DescriptorHeap,
    desc: &D3D12_RESOURCE_DESC,
    host_res: &ID3D12Resource,
    lut_scale: f32,
) {
    let words = bake_constants(desc, lut_scale);
    let gx = (desc.Width as u32).div_ceil(8).max(1);
    let gy = desc.Height.div_ceil(8).max(1);
    let gz = u32::from(desc.DepthOrArraySize).div_ceil(4).max(1);
    list.keep(uav_heap);
    // SAFETY: open command list, our shader-visible heap with 3D UAV at slot 0.
    unsafe {
        list.list.SetDescriptorHeaps(&[Some(uav_heap.clone())]);
        let uav_gpu = uav_heap.GetGPUDescriptorHandleForHeapStart();
        list.list.SetComputeRootSignature(&bake.root);
        list.list.SetComputeRoot32BitConstants(0, 8, words.as_ptr().cast(), 0);
        list.list.SetComputeRootDescriptorTable(1, uav_gpu);
        list.list.SetPipelineState(&bake.pso);
        list.list.Dispatch(gx, gy, gz);
        record_textures(&list.list, &[uav_texture_barrier(host_res)]);
    }
}

/// Diagnostic probe values captured once at `CS_BakeACES` dispatch.
pub(crate) struct BakeProbe<'a> {
    pub dispatch: [u32; 3],
    pub cbv0_floats: &'a [f32],
    pub cbv1_floats: &'a [f32],
    pub s28_probe: Option<f32>,
}

/// Runs after the title dispatches `CS_BakeACESWithGamutCompressTonemapOnlyLUT_QuasiLogShaper`.
/// Backs up the original ACES LUT and overwrites the LUT when RenoDX is enabled.
/// Returns `true` if compute root signature / pipeline state / heaps on `list` changed.
pub(crate) fn after_bake_lut(
    list: &HostList,
    title_res: This,
    host_res: &ID3D12Resource,
    probe: &BakeProbe<'_>,
) -> bool {
    if mode() == Mode::Off || !crate::hdr::hdr_active() {
        return false;
    }
    let Some(host_ctx) = host() else {
        return false;
    };
    // SAFETY: live D3D12 resource.
    let desc = unsafe { host_res.GetDesc() };
    static PROBED: AtomicBool = AtomicBool::new(false);
    if !PROBED.swap(true, Ordering::Relaxed) {
        tracing::info!(
            dims = ?[desc.Width, u64::from(desc.Height), u64::from(desc.DepthOrArraySize)],
            format = desc.Format.0,
            dispatch = ?probe.dispatch,
            s28_probe = ?probe.s28_probe,
            cbv0 = ?probe.cbv0_floats,
            cbv1 = ?probe.cbv1_floats,
            "renodx: bake LUT probe"
        );
    }
    if desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE3D
        || desc.Width == 0
        || desc.Height == 0
        || desc.DepthOrArraySize == 0
    {
        return false;
    }

    let lut_scale = if is_unorm_format(desc.Format) { 1.0 / LUT_NORM_CAP_NITS } else { 1.0 };

    let readable =
        D3D12_RESOURCE_STATE_COPY_SOURCE | D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
    let kept = {
        let lut = LUT.lock().unwrap_or_else(|e| e.into_inner());
        lut.as_ref()
            .filter(|s| {
                s.host_res.as_raw() == host_res.as_raw()
                    && s.desc.Width == desc.Width
                    && s.desc.Height == desc.Height
                    && s.desc.DepthOrArraySize == desc.DepthOrArraySize
                    && s.desc.MipLevels == desc.MipLevels
                    && s.desc.Format == desc.Format
            })
            .map(|s| (s.orig_backup.clone(), s.uav_heap.clone()))
    };
    let (orig_backup, uav_heap, backup_before) = match kept {
        Some((backup, heap)) => (backup, heap, Some(readable)),
        None => {
            let Some(backup) = create_lut_backup(&host_ctx.device, &desc) else {
                return false;
            };
            let Some(heap) = create_uav_heap(&host_ctx.device, host_res, &backup, &desc) else {
                return false;
            };
            (backup, heap, None)
        }
    };

    // Capture the original ACES LUT into `orig_backup` so OFF/SDR can restore it instantaneously.
    let sub_all = [u32::MAX, 0, 0, 0, 0, 0];
    let [lut_to_copy, lut_back_uav] = around(host_res, sub_all, LAYOUT_UNORDERED_ACCESS, ACCESS_COPY_SOURCE);
    list.keep(host_res);
    list.keep(&orig_backup);
    // SAFETY: live resources; orig_backup starts in COPY_DEST and host_res is transitioned around the copy.
    unsafe {
        if let Some(before) = backup_before {
            list.list.ResourceBarrier(&[transition(&orig_backup, before, D3D12_RESOURCE_STATE_COPY_DEST)]);
        }
        record_textures(&list.list, &[lut_to_copy]);
        list.list.CopyResource(&orig_backup, host_res);
        record_textures(&list.list, &[lut_back_uav]);
        list.list.ResourceBarrier(&[transition(
            &orig_backup,
            D3D12_RESOURCE_STATE_COPY_DEST,
            readable,
        )]);
    }

    let cfg_gen = CONFIG_GEN.load(Ordering::Relaxed);
    let mut touched = false;
    let mut passes = PASSES.lock().unwrap_or_else(|e| e.into_inner());
    if !passes.failed && passes.bake.is_none() {
        passes.bake = compile_bake(&host_ctx.device);
        if passes.bake.is_none() {
            passes.failed = true;
            tracing::warn!("renodx: failed to compile LUT bake shader");
        }
    }
    if let Some(bake) = &passes.bake {
        dispatch_bake(list, bake, &uav_heap, &desc, host_res, lut_scale);
        touched = true;
    }

    let mut lut = LUT.lock().unwrap_or_else(|e| e.into_inner());
    *lut = Some(LutState {
        title_res,
        host_res: host_res.clone(),
        desc,
        orig_backup,
        uav_heap,
        baked_gen: cfg_gen,
        lut_scale,
    });
    HAS_LUT.store(true, Ordering::Relaxed);
    touched
}

/// Runs before `PS_BlitHDRACES` draws. Handles live LUT rebaking on F10 changes and
/// restores the title's original ACES LUT when RenoDX is turned off or HDR ends.
/// Returns `true` if command list state / descriptor heaps were modified.
pub(crate) fn sync_lut(list: &HostList) -> bool {
    let sub_all = [u32::MAX, 0, 0, 0, 0, 0];
    if mode() == Mode::Off || !crate::hdr::hdr_active() {
        let mut lut_guard = LUT.lock().unwrap_or_else(|e| e.into_inner());
        HAS_LUT.store(false, Ordering::Relaxed);
        let Some(state) = lut_guard.take() else {
            return false;
        };
        if !crate::resource::host_resource(state.title_res)
            .is_some_and(|r| r.as_raw() == state.host_res.as_raw())
        {
            return false;
        }
        let [there, back] = around(
            &state.host_res,
            sub_all,
            LAYOUT_SHADER_RESOURCE,
            ACCESS_COPY_DEST,
        );
        list.keep(&state.host_res);
        list.keep(&state.orig_backup);
        // SAFETY: live resources; orig_backup stays in COPY_SOURCE | NON_PIXEL_SHADER_RESOURCE.
        unsafe {
            record_textures(&list.list, &[there]);
            list.list.CopyResource(&state.host_res, &state.orig_backup);
            record_textures(&list.list, &[back]);
        }
        return true;
    }

    let Some(host_ctx) = host() else {
        return false;
    };
    let cur_gen = CONFIG_GEN.load(Ordering::Relaxed);
    let mut lut_guard = LUT.lock().unwrap_or_else(|e| e.into_inner());
    let Some(state) = lut_guard.as_mut() else {
        HAS_LUT.store(false, Ordering::Relaxed);
        return false;
    };
    if state.baked_gen == cur_gen {
        return false;
    }
    if !crate::resource::host_resource(state.title_res)
        .is_some_and(|r| r.as_raw() == state.host_res.as_raw())
    {
        return false;
    }

    let mut passes = PASSES.lock().unwrap_or_else(|e| e.into_inner());
    if !passes.failed && passes.bake.is_none() {
        passes.bake = compile_bake(&host_ctx.device);
        if passes.bake.is_none() {
            passes.failed = true;
            tracing::warn!("renodx: failed to compile LUT bake shader");
        }
    }
    let Some(bake) = &passes.bake else {
        return false;
    };
    let [there, back] = around(
        &state.host_res,
        sub_all,
        LAYOUT_SHADER_RESOURCE,
        ACCESS_UNORDERED_ACCESS,
    );
    list.keep(&state.host_res);
    record_textures(&list.list, &[there]);
    dispatch_bake(
        list,
        bake,
        &state.uav_heap,
        &state.desc,
        &state.host_res,
        state.lut_scale,
    );
    record_textures(&list.list, &[back]);
    state.baked_gen = cur_gen;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const BT709_TO_AP1: [[f64; 3]; 3] = [
        [0.6130974, 0.3395231, 0.0473795],
        [0.0701937, 0.9163539, 0.0134524],
        [0.0206156, 0.1095698, 0.8698146],
    ];

    const AP1_TO_BT2020_D65: [[f64; 3]; 3] = [
        [1.0258247, -0.0200532, -0.0057716],
        [-0.0022344, 1.0045865, -0.0023521],
        [-0.0050134, -0.0252901, 1.0303034],
    ];

    const P709_TO_P2020: [[f64; 3]; 3] = [
        [0.6274039, 0.3292830, 0.0433131],
        [0.0690973, 0.9195404, 0.0113623],
        [0.0163914, 0.0880133, 0.8955953],
    ];

    fn mul3(a: &[[f64; 3]; 3], b: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
        let mut out = [[0.0; 3]; 3];
        for i in 0..3 {
            for j in 0..3 {
                out[i][j] = a[i][0] * b[0][j] + a[i][1] * b[1][j] + a[i][2] * b[2][j];
            }
        }
        out
    }

    #[test]
    fn ap1_matrices_compose_to_bt709_to_bt2020() {
        let composed = mul3(&AP1_TO_BT2020_D65, &BT709_TO_AP1);
        for (row_a, row_b) in composed.iter().zip(P709_TO_P2020.iter()) {
            for (x, y) in row_a.iter().zip(row_b.iter()) {
                assert!((x - y).abs() < 1e-5, "mismatch: {x} vs {y}");
            }
        }
    }

    #[test]
    fn reno_curve_anchors_midgray_and_respects_peak() {
        let daniele = |x: f64, n: f64, g: f64, c: f64, c_d: f64, t_1: f64| -> f64 {
            let n_r = 100.0;
            let m_0 = n / n_r;
            let m_1 = 0.5 * (m_0 + (m_0 * (m_0 + 4.0 * t_1)).sqrt());
            let r_hit = 128.0 + 128.0 * (m_0.ln() / 100.0f64.ln());
            let u = ((r_hit / m_1) / ((r_hit / m_1) + 1.0)).powf(g);
            let m = m_1 / u;
            let c_t = c_d / n_r;
            let g_ip = 0.5 * (c_t + (c_t * (c_t + 4.0 * t_1)).sqrt());
            let p1 = (g_ip / m).powf(1.0 / g);
            let g_ipp2 = -m_1 * p1 / (p1 - 1.0);
            let w_2 = c / g_ipp2;
            let s_2 = w_2 * m_1;
            let u_2 = ((r_hit / m_1) / ((r_hit / m_1) + w_2)).powf(g);
            let m_2 = m_1 / u_2;
            let ts = (x / (x + s_2)).powf(g) * m_2;
            ((ts * ts) / (ts + t_1)).min(m_0)
        };
        let pw = 203.0;
        let n = (1600.0 / pw) * 100.0;
        let midgray_nits = daniele(0.18, n, 1.15, 0.18, 10.0, 0.015) * pw;
        let shadow_nits = daniele(0.00264, n, 1.15, 0.18, 10.0, 0.015) * pw;
        let peak_nits = daniele(1000.0, n, 1.15, 0.18, 10.0, 0.015) * pw;
        assert!((midgray_nits - 20.3).abs() < 0.1, "midgray_nits={midgray_nits}");
        assert!(shadow_nits < 0.05, "shadow_nits={shadow_nits}");
        assert!(peak_nits <= 1600.0 + 1e-3, "peak_nits={peak_nits}");
        assert!(daniele(50.0, n, 1.15, 0.18, 10.0, 0.015) > daniele(1.0, n, 1.15, 0.18, 10.0, 0.015));
    }

    #[test]
    fn role_tags_target_hdr_shaders() {
        assert_eq!(
            role(
                "compute",
                b"...postfx_aces:CS_BakeACESWithGamutCompressTonemapOnlyLUT_QuasiLogShaper..."
            ),
            Some(Role::BakeAcesLut)
        );
        assert_eq!(role("pixel", b"...PS_BlitHDRACES_8811c139..."), Some(Role::BlitHdrAces));
        assert_eq!(
            role(
                "pixel",
                b"...CS_BakeACESWithGamutCompressTonemapOnlyLUT_QuasiLogShaper..."
            ),
            None
        );
    }

    #[test]
    fn off_mode_never_overrides_hdr_paper_white() {
        ask_mode(None);
        ask_paper_white(None);
        assert!(!is_active());
        assert!((crate::hdr::paper_white() - 150.0).abs() < 1e-4);

        ask_paper_white(Some(250.0));
        assert!((crate::hdr::paper_white() - 150.0).abs() < 1e-4);

        ask_mode(Some(1));
        assert!(is_active());
        assert!((crate::hdr::paper_white() - 250.0).abs() < 1e-4);

        ask_paper_white(None);
        assert!((crate::hdr::paper_white() - 150.0).abs() < 1e-4);

        ask_paper_white(Some(300.0));
        assert!((crate::hdr::paper_white() - 300.0).abs() < 1e-4);

        ask_mode(Some(0));
        assert!(!is_active());
        assert!((crate::hdr::paper_white() - 150.0).abs() < 1e-4);
    }
}
