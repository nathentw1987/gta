// Adapted from MFG-Unlocker 1.7.3 sdk_pacing.cpp's plain-owner path (MIT).
// The standalone native helper omitted this path: stock XeFG software pacing
// waits for the first generated frame and real frame, but not extra MFG outputs.
#include "upstream/xess/port/port_support.h"
#include "native_pacing.h"
#include "third_party/minhook-1.3.4/include/MinHook.h"
#include <intrin.h>
#include <atomic>
#include <memory>

namespace native_pacing {
namespace {
using Present = HRESULT(*)(void*, UINT, UINT, uint64_t, const DXGI_PRESENT_PARAMETERS*, ID3D12Resource* const*, bool);
using Pace = bool(*)(void*, const void*, uint8_t, const void*, uint32_t);
struct Owner {
    uintptr_t context{}, implementation{}, chain{}, presenter{}, native{}, device{};
    std::atomic<bool> disabled{};
    std::atomic<unsigned> notes{}, skips{};
};
using Owners = std::vector<std::shared_ptr<Owner>>;
struct Route {
    HMODULE provider{};
    Present original{};
    Pace pace{};
    uintptr_t returnSite{}, implTable{}, chainTable{}, getter{};
    xess_layout::Fields fields{};
    std::atomic<bool> enabled{};
    std::atomic<std::shared_ptr<const Owners>> owners{};
};
static Route* route{}; // pinned for process lifetime; published before hook activation
static std::mutex installMutex;
static std::atomic<uint64_t> paced{};

bool Read(uintptr_t address, void* data, size_t bytes) noexcept {
    if (address < 0x10000 || bytes > 512 || address > UINTPTR_MAX-bytes) return false;
    __try { std::memcpy(data,reinterpret_cast<const void*>(address),bytes); return true; }
    __except (GetExceptionCode()==EXCEPTION_ACCESS_VIOLATION || GetExceptionCode()==EXCEPTION_GUARD_PAGE
        || GetExceptionCode()==EXCEPTION_IN_PAGE_ERROR ? EXCEPTION_EXECUTE_HANDLER : EXCEPTION_CONTINUE_SEARCH) { return false; }
}
template<class T> bool Value(uintptr_t at,T& out) noexcept { return Read(at,&out,sizeof(out)); }
template<class T,size_t N> T At(const std::array<unsigned char,N>& data,size_t at) noexcept {
    T out{}; if (at<=N && sizeof(T)<=N-at) std::memcpy(&out,data.data()+at,sizeof(out)); return out;
}
bool Parts(const Route& r,uintptr_t context,uintptr_t& implementation,uintptr_t& chain) noexcept {
    uint32_t magic{}; uintptr_t table{},getter{};
    return Value(context,magic) && magic==0x47466558 && Value(context+8,implementation)
        && Value(implementation,table) && table==r.implTable && Value(table+0x80,getter) && getter==r.getter
        && Value(implementation+r.fields.implementationChain,chain) && Value(chain,table) && table==r.chainTable;
}
bool Live(const Route& r,const Owner& o) noexcept {
    uintptr_t implementation{},chain{},presenter{},native{},device{};
    uint8_t intel{},hardware{},software{};
    return !o.disabled.load(std::memory_order_relaxed) && Parts(r,o.context,implementation,chain)
        && implementation==o.implementation && chain==o.chain
        && Value(chain+r.fields.chainPresenter,presenter) && presenter==o.presenter
        && Value(chain+r.fields.chainNative,native) && native==o.native
        && Value(presenter+0x18,native) && native==o.native
        && Value(presenter,device) && device==o.device
        && Value(presenter+0x64,intel) && !intel && Value(presenter+0x340,hardware) && !hardware
        && Value(presenter+0x341,software) && software==1;
}
struct Extra { const void* bundle{}; const void* summary{}; uint32_t index{}; uint8_t firstFence{}; };
const char* Prepare(const Route& r,const Owner& o,uintptr_t returnAddress,uintptr_t returnSlot,
    UINT sync,UINT flags,uint64_t frame,const DXGI_PRESENT_PARAMETERS* params,ID3D12Resource* const* resource,Extra& out) noexcept {
    if (returnAddress!=r.returnSite || sync || (flags & ~UINT(DXGI_PRESENT_ALLOW_TEARING))) return "site_or_present_mode";
    constexpr uintptr_t summaryOffset=0x48,bundleOffset=0xf8;
    const auto* tib=reinterpret_cast<const NT_TIB*>(NtCurrentTeb());
    if ((returnSlot&7) || returnSlot<uintptr_t(tib->StackLimit) || returnSlot>uintptr_t(tib->StackBase)
        || bundleOffset+8>uintptr_t(tib->StackBase)-returnSlot) return "caller_stack";
    uintptr_t saved{},bundle{};
    std::memcpy(&saved,reinterpret_cast<const void*>(returnSlot),8);
    std::memcpy(&bundle,reinterpret_cast<const void*>(returnSlot+bundleOffset),8);
    if (saved!=returnAddress || !bundle || !Live(r,o)) return "owner_changed";
    std::array<unsigned char,0xc1> data{};
    std::array<int64_t,2> summary{};
    std::memcpy(summary.data(),reinterpret_cast<const void*>(returnSlot+summaryOffset),sizeof(summary));
    if (!Read(bundle,data.data(),data.size())) return "bundle_read";
    const auto resources=At<uintptr_t>(data,0),count=At<uint64_t>(data,8),slot=uintptr_t(resource);
    if (count<2 || count>3 || !resources || slot<=resources || slot-resources>=count*8 || ((slot-resources)&7)) return "output_index";
    if (At<UINT>(data,0x28)!=sync || At<UINT>(data,0x2c)!=flags || At<uint64_t>(data,0x30)!=frame
        || uintptr_t(params)!=bundle+0x38) return "bundle_arguments";
    uintptr_t texture{};
    if (!Value(slot,texture) || !texture) return "output_texture";
    if (summary[0]<1 || summary[0]>9 || summary[1]<1000 || summary[1]>250000000) return "timing_history";
    out={reinterpret_cast<void*>(bundle),reinterpret_cast<void*>(returnSlot+summaryOffset),
        uint32_t((slot-resources)/8),uint8_t(data[0xc0]&1)};
    return nullptr;
}
bool InvokePace(Pace fn,void* presenter,const Extra& e,bool& ok) noexcept {
    __try { const bool result=fn(presenter,e.bundle,e.firstFence,e.summary,e.index);ok=true;return result; }
    __except (GetExceptionCode()==EXCEPTION_ACCESS_VIOLATION || GetExceptionCode()==EXCEPTION_IN_PAGE_ERROR
        ? EXCEPTION_EXECUTE_HANDLER : EXCEPTION_CONTINUE_SEARCH) {ok=false;return false;}
}
__declspec(noinline) HRESULT HookPresent(void* presenter,UINT sync,UINT flags,uint64_t frame,
    const DXGI_PRESENT_PARAMETERS* params,ID3D12Resource* const* resource,bool generated) {
    const auto caller=reinterpret_cast<uintptr_t>(_ReturnAddress());
    const auto slot=reinterpret_cast<uintptr_t>(_AddressOfReturnAddress());
    const auto error=GetLastError();
    auto* r=route;
    if (generated && r->enabled.load(std::memory_order_acquire) && caller==r->returnSite) {
        try {
            const auto owners=r->owners.load(std::memory_order_acquire);
            if (owners) for (const auto& o:*owners) {
                if (o->presenter!=uintptr_t(presenter) || o->disabled.load()) continue;
                Extra extra{};
                if (const auto* why=Prepare(*r,*o,caller,slot,sync,flags,frame,params,resource,extra)) {
                    if(o->skips.fetch_add(1)<3) xess_mod::WriteLog("native_extra_pacing_skip",std::string("\"reason\":\"")+why+"\"");
                    break;
                }
                bool okay{}; const bool waited=InvokePace(r->pace,presenter,extra,okay);
                if (!okay) {o->disabled.store(true);xess_mod::WriteLog("native_extra_pacing_disabled","\"reason\":\"sdk_exception\"");}
                else {
                    paced.fetch_add(1);
                    if(o->notes.fetch_add(1)<4) xess_mod::WriteLog("native_extra_pacing","\"index\":"+std::to_string(extra.index)+",\"waited\":"+(waited?"true":"false"));
                }
                break;
            }
        } catch (...) {} // Original Present arguments, return and last-error contract are preserved.
    }
    SetLastError(error);
    return r->original(presenter,sync,flags,frame,params,resource,generated);
}
void Install(HMODULE provider) {
    if (route) {if(route->provider!=provider || !route->enabled.load())throw std::runtime_error("pacing_install_state");return;}
    const auto& layout=xess_layout::Get(provider);
    // Also verify the complete extra-output caller that supplies stack fields.
    for (auto f:{0x21f730u,0x21ee30u,0x220130u}) layout.VerifyFunction(provider,f);
    auto* r=new Route;
    r->provider=provider;r->fields=layout.fields;
    const auto base=uintptr_t(provider);
    r->returnSite=base+layout.Rva(0x2202ed);
    r->implTable=base+layout.Rva(0x157c3a0);r->chainTable=base+layout.Rva(0x157a980);r->getter=base+layout.Rva(0xf410);
    r->pace=reinterpret_cast<Pace>(base+layout.Rva(0x21ee30));
    HMODULE pinned{};
    if(!GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS|GET_MODULE_HANDLE_EX_FLAG_PIN,
        reinterpret_cast<LPCWSTR>(&HookPresent),&pinned)){delete r;throw std::runtime_error("pacing_helper_pin");}
    const auto initialized=MH_Initialize();
    if(initialized!=MH_OK && initialized!=MH_ERROR_ALREADY_INITIALIZED){delete r;throw std::runtime_error("pacing_minhook");}
    auto* target=reinterpret_cast<void*>(base+layout.Rva(0x21f730));
    if(MH_CreateHook(target,reinterpret_cast<void*>(&HookPresent),reinterpret_cast<void**>(&r->original))!=MH_OK){delete r;throw std::runtime_error("pacing_hook_create");}
    route=r;
    if(MH_EnableHook(target)!=MH_OK)throw std::runtime_error("pacing_hook_enable");
    r->enabled.store(true,std::memory_order_release);
    xess_mod::WriteLog("native_extra_pacing_installed","\"sdk_deadlines_unchanged\":true,\"output_queue_added\":false");
}
}
bool Register(HMODULE provider,void* context,ID3D12Device* device,std::string& error) noexcept {
    try {
        std::lock_guard lock(installMutex);
        if(!context || !device)throw std::runtime_error("pacing_register_arguments");
        Install(provider);
        auto o=std::make_shared<Owner>();o->context=uintptr_t(context);o->device=uintptr_t(device);
        if(!Parts(*route,o->context,o->implementation,o->chain)
            || !Value(o->chain+route->fields.chainPresenter,o->presenter)
            || !Value(o->chain+route->fields.chainNative,o->native) || !Live(*route,*o))throw std::runtime_error("pacing_context_identity");
        const auto previous=route->owners.load(std::memory_order_acquire);
        auto next=previous?std::make_shared<Owners>(*previous):std::make_shared<Owners>();
        for(auto& old:*next) if(old->context==o->context){old->disabled.store(true);old=o;route->owners.store(next);return true;}
        if(next->size()>=16)throw std::runtime_error("pacing_context_capacity");
        next->push_back(o);route->owners.store(next,std::memory_order_release);
        xess_mod::WriteLog("native_extra_pacing_registered","\"software_pacing\":true");
        return true;
    } catch(const std::exception& e){error=e.what();} catch(...){error="pacing_exception";}
    return false;
}
void Unregister(void* context) noexcept {
    std::lock_guard lock(installMutex);
    if (!route) return;
    try {
        const auto old=route->owners.load(std::memory_order_acquire);
        if (!old) return;
        auto next=std::make_shared<Owners>();
        for (const auto& owner:*old) {
            if (owner->context==uintptr_t(context)) owner->disabled.store(true);
            else next->push_back(owner);
        }
        route->owners.store(next,std::memory_order_release);
    } catch (...) {} // Keeping a disabled registration is safe after SDK teardown.
}
void Clear() noexcept {
    std::lock_guard lock(installMutex);
    if(route)route->owners.store({});
}
uint64_t Paced() noexcept {return paced.load();}
}
