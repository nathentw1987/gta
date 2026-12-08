// Explicit XeSS integration for LARP. Model and unlock code: MFG Unlocker 1.7.3 (MIT).
// XeSS owns its swap chain, tagging, frame IDs and pacing; no DXGI or upscaler hooks.
#include "upstream/xess/port/port_support.h"
#include "upstream/xess/port/shader_port.h"
#include "upstream/xess/port/model_port.h"
#include "upstream/xess/host_unlock.h"
#ifdef NATIVE_EXTRA_PACING
#include "native_pacing.h"
#endif

namespace xess_mod {
void WriteLog(const char* stage, const std::string& fields) noexcept {
    std::fprintf(stderr, "LARP native XeMFG: %s %s\n", stage, fields.c_str());
    std::fflush(stderr);
}
}

namespace {
struct State {
    HMODULE fg{}, ll{}, payload{};
    std::unique_ptr<ShaderPort> shaders;
    std::unique_ptr<ModelPort> model;
    std::unique_ptr<xess_host_unlock::Unlock> unlock;
    uint32_t capacity{};
    ~State() { if (payload) FreeLibrary(payload); }
};
// Kept for the process lifetime. Only explicit shutdown after context destruction restores it.
State* state{};
std::mutex initializeMutex;
void check_module(HMODULE module, const char* expected) {
    wchar_t path[32768]{};
    if (!module || !GetModuleFileNameW(module, path, 32768) || sha256(path) != expected)
        throw std::runtime_error("unrecognized_runtime_sha256");
}
}

extern "C" __declspec(dllexport) int LarpXeMfgInitialize(
    HMODULE fg, HMODULE ll, const wchar_t* payloadPath, ID3D12Device* device, uint32_t generated,
    char* error, uint32_t errorSize) noexcept {
    std::lock_guard lock(initializeMutex);
    try {
        ComPtr<IDXGIFactory4> factory;
        ComPtr<IDXGIAdapter1> adapter;
        DXGI_ADAPTER_DESC1 description{};
        if (!device || FAILED(CreateDXGIFactory1(IID_PPV_ARGS(&factory))) ||
            FAILED(factory->EnumAdapterByLuid(device->GetAdapterLuid(), IID_PPV_ARGS(&adapter))) ||
            FAILED(adapter->GetDesc1(&description))) throw std::runtime_error("adapter_query_failed");
        const UINT vendor = description.VendorId;
        if (generated < 1 || generated > 3 || vendor != 0x1002)
            throw std::runtime_error("this_build_supports_AMD_2x_to_4x");
        if (state) {
            if (state->fg == fg && state->ll == ll && state->capacity >= generated) return 0;
            throw std::runtime_error("a_different_runtime_or_capacity_is_already_active");
        }
        check_module(fg, "ec5e0c65e075570c6ede72618bb666d0be0c2e10b2ea9762c0fe8cb8e375ab27");
        check_module(ll, "d2030dcd694fda8f2ec7e044b13e6db8f0b56d4ba9113a5efad334e3f3ded8c7");
        if (!payloadPath || sha256(payloadPath) != "ae31d1d40ad47c017e7a61c94b40ee828475ebc544bf4a84711c70b7fa46db7c")
            throw std::runtime_error("unrecognized_MFG_payload_sha256");
        if (!xess_layout::Pair(fg, ll)) throw std::runtime_error("runtime_layout_not_supported");
        auto made = std::make_unique<State>();
        made->fg = fg; made->ll = ll; made->capacity = generated;
        made->payload = LoadLibraryExW(payloadPath, nullptr, LOAD_LIBRARY_AS_DATAFILE);
        if (!made->payload) throw std::runtime_error("payload_datafile_load_failed");
        made->shaders = std::make_unique<ShaderPort>(fg, made->payload, vendor);
        made->model = std::make_unique<ModelPort>(fg, true, true);
        made->unlock = std::make_unique<xess_host_unlock::Unlock>(fg, ll, uint8_t(generated), false);
        state = made.release();
        xess_mod::WriteLog("ready", "\"model\":\"ported_mfg_model\",\"max_generated\":"+std::to_string(generated));
        if (error && errorSize) error[0] = 0;
        return 0;
    } catch (const std::exception& failure) {
        if (error && errorSize) snprintf(error, errorSize, "%s", failure.what());
        xess_mod::WriteLog("rejected", failure.what());
        return -1;
    } catch (...) {
        if (error && errorSize) snprintf(error, errorSize, "unknown_initialization_error");
        return -1;
    }
}

// Tests call this only after both contexts and all swap-chain references have been destroyed.
extern "C" __declspec(dllexport) int LarpXeMfgShutdown() noexcept {
    std::lock_guard lock(initializeMutex);
    if (!state) return 0;
    try {
#ifdef NATIVE_EXTRA_PACING
        native_pacing::Clear();
#endif
        state->unlock->Restore();
        state->model.reset();
        state->shaders.reset();
        delete state; state = nullptr;
        return 0;
    } catch (...) { return -1; }
}
#ifdef NATIVE_EXTRA_PACING
extern "C" __declspec(dllexport) int LarpXeMfgRegisterPacing(void* context,ID3D12Device* device,char* error,uint32_t size) noexcept {
    std::lock_guard lock(initializeMutex);
    std::string why;
    if(!state || !native_pacing::Register(state->fg,context,device,why)) {
        if(error && size) snprintf(error,size,"%s",state?why.c_str():"model_not_initialized");
        return -1;
    }
    if(error && size)error[0]=0;
    return 0;
}
extern "C" __declspec(dllexport) void LarpXeMfgUnregisterPacing(void* context) noexcept { native_pacing::Unregister(context); }
extern "C" __declspec(dllexport) uint64_t LarpXeMfgPacedCount() noexcept {return native_pacing::Paced();}
#endif
