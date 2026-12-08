//! Direct D3D12 ANR provider. Its model files live alongside its DLL.
//! Load on first use so selecting another generator never initializes ANR.
use crate::dlss::{
    CreateFeature, EvaluateFeature, NGX_VERSION_API, Params, ReleaseFeature, result_text, succeeded,
};
use std::{ffi::c_void, os::windows::ffi::OsStrExt, path::PathBuf, sync::OnceLock};
use windows::core::Interface;
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
    LoadLibraryExW,
};

type Init = unsafe extern "C" fn(u64, *const u16, *mut c_void, u32, *const c_void) -> u32;
type Populate = unsafe extern "C" fn(*mut Params) -> u32;

pub(super) struct Runtime {
    pub create: CreateFeature,
    pub evaluate: EvaluateFeature,
    pub release: ReleaseFeature,
    pub populate: Populate,
}

fn path() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    Ok(exe.with_file_name("anr").join("anr_fg.dll"))
}

pub(super) fn available() -> Result<u32, String> {
    let dll = path()?;
    if !dll.is_file() {
        return Err(format!("missing {}", dll.display()));
    }
    // This adapter uses the NVIDIA core's native parameter map.
    crate::dlss::ngx().ok_or("ANR needs an initialized NGX parameter allocator")?;
    Ok(1)
}

/// Query the provider once, only when ANR is selected.
pub(super) fn limit() -> Result<u32, String> {
    static LIMIT: OnceLock<Result<u32, String>> = OnceLock::new();
    LIMIT
        .get_or_init(|| {
            let ngx = crate::dlss::ngx().ok_or("NGX is not ready")?;
            let provider = runtime()?;
            let _held = crate::dlss::lock();
            let mut params = std::ptr::null_mut();
            // The NGX core owns this map. ANR writes its own capabilities into it.
            let result = unsafe { (ngx.allocate)(&mut params) };
            if !succeeded(result) || params.is_null() {
                return Err(format!("ANR parameter map: {}", result_text(result)));
            }
            let result = unsafe { (provider.populate)(params) };
            let map = crate::dlss::Map {
                params,
                layout: ngx.layout,
            };
            let count = if succeeded(result) {
                Ok(map
                    .get_u32(c"DLSSG.MultiFrameCountMax")
                    .unwrap_or(1)
                    .clamp(1, 5))
            } else {
                Err(format!("ANR capability query: {}", result_text(result)))
            };
            unsafe { (ngx.destroy)(params) };
            count
        })
        .clone()
}

pub(super) fn runtime() -> Result<&'static Runtime, &'static str> {
    static PROVIDER: OnceLock<Result<Runtime, String>> = OnceLock::new();
    PROVIDER.get_or_init(load).as_ref().map_err(String::as_str)
}

fn load() -> Result<Runtime, String> {
    let host = crate::host::host().ok_or("no D3D12 device")?;
    let dll = path()?;
    let wide: Vec<_> = dll.as_os_str().encode_wide().chain(Some(0)).collect();
    // Keep the module loaded for the lifetime of its feature function pointers.
    let module = unsafe {
        LoadLibraryExW(
            wide.as_ptr(),
            std::ptr::null_mut(),
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
        )
    };
    if module.is_null() {
        return Err(format!(
            "{}: {}",
            dll.display(),
            std::io::Error::last_os_error()
        ));
    }
    macro_rules! export {
        ($name:literal, $ty:ty) => {{
            let name = concat!("NVSDK_NGX_D3D12_", $name, "\0");
            let f = unsafe { GetProcAddress(module, name.as_ptr()) }
                .ok_or_else(|| format!("missing ANR export {}", $name))?;
            // ANR exposes the D3D12 NGX provider ABI for these named exports.
            unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize, $ty>(f) }
        }};
    }
    let init = export!("Init_Ext", Init);
    let provider = Runtime {
        create: export!("CreateFeature", CreateFeature),
        evaluate: export!("EvaluateFeature", EvaluateFeature),
        release: export!("ReleaseFeature", ReleaseFeature),
        populate: export!("PopulateParameters_Impl", Populate),
    };
    let data: Vec<_> = std::env::temp_dir()
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    let result = unsafe {
        init(
            1,
            data.as_ptr(),
            host.device.as_raw(),
            NGX_VERSION_API,
            std::ptr::null(),
        )
    };
    if !succeeded(result) {
        return Err(format!("ANR Init_Ext: {}", result_text(result)));
    }
    Ok(provider)
}
