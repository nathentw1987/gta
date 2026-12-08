// Executes Intel's SDK and the ported model on the real GPU, without loading the game.
#include <windows.h>
#include <d3d12.h>
#include <d3d12sdklayers.h>
#include <dxgi1_6.h>
#include <wrl/client.h>
#include <xefg_swapchain_d3d12.h>
#include <xell_d3d12.h>
#include <cstdio>
#include <cstring>
#include <filesystem>
#include <future>
#include <thread>
#include <stdexcept>
#include <string>
#include <vector>
using Microsoft::WRL::ComPtr;
constexpr UINT W=512,H=288;
extern "C" {
__declspec(dllexport) extern const UINT D3D12SDKVersion=620;
__declspec(dllexport) const char* D3D12SDKPath=".\\D3D12\\";
}
void hr(HRESULT result,const char* step) { if(FAILED(result)){printf("FAIL %s: %08lx\n",step,result);throw std::runtime_error(step);} }
void xe(int result,const char* step) { if(result<0){printf("FAIL %s: %d\n",step,result);throw std::runtime_error(step);} }
template<class T>T load(HMODULE module,const char* name){auto p=GetProcAddress(module,name);if(!p)throw std::runtime_error(name);return reinterpret_cast<T>(p);}
D3D12_RESOURCE_BARRIER transition(ID3D12Resource* resource,D3D12_RESOURCE_STATES before,D3D12_RESOURCE_STATES after){
    D3D12_RESOURCE_BARRIER b{};b.Type=D3D12_RESOURCE_BARRIER_TYPE_TRANSITION;b.Transition={resource,D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,before,after};return b;
}
void sdklog(const char* text,xefg_swapchain_logging_level_t level,void*){printf("XeSS %u: %s\n",unsigned(level),text);}

int wmain(int argc,wchar_t** argv){
 try {
    if(argc<3){puts("gpu_probe <runtime folder> <stock|mfg>");return 2;}
    const std::filesystem::path root=argv[1];const bool mfg=std::wstring(argv[2])==L"mfg";
    ComPtr<ID3D12Debug> debug;
    if(SUCCEEDED(D3D12GetDebugInterface(IID_PPV_ARGS(&debug)))){debug->EnableDebugLayer();puts("D3D12 debug layer enabled");}
    ComPtr<ID3D12Device> device; hr(D3D12CreateDevice(nullptr,D3D_FEATURE_LEVEL_12_0,IID_PPV_ARGS(&device)),"device");
    ComPtr<IDXGIFactory4> factory;hr(CreateDXGIFactory1(IID_PPV_ARGS(&factory)),"factory");
    ComPtr<IDXGIAdapter1> adapter;hr(factory->EnumAdapterByLuid(device->GetAdapterLuid(),IID_PPV_ARGS(&adapter)),"adapter");
    DXGI_ADAPTER_DESC1 adapterDesc{};hr(adapter->GetDesc1(&adapterDesc),"adapter description");
    printf("Adapter: %ls; mode=%s\n",adapterDesc.Description,mfg?"ported MFG":"stock XeSS");
    auto fg=LoadLibraryExW((root/L"libxess_fg.dll").c_str(),nullptr,LOAD_WITH_ALTERED_SEARCH_PATH);
    auto ll=LoadLibraryExW((root/L"libxell.dll").c_str(),nullptr,LOAD_WITH_ALTERED_SEARCH_PATH);
    if(!fg||!ll)throw std::runtime_error("SDK modules");
    HMODULE helper{};using Shutdown=int(*)();Shutdown shutdown{};
    if(mfg){
        helper=LoadLibraryExW((root/L"larp_xess_mfg.dll").c_str(),nullptr,LOAD_WITH_ALTERED_SEARCH_PATH);
        using Initialize=int(*)(HMODULE,HMODULE,const wchar_t*,ID3D12Device*,uint32_t,char*,uint32_t);
        auto initialize=load<Initialize>(helper,"LarpXeMfgInitialize");shutdown=load<Shutdown>(helper,"LarpXeMfgShutdown");
        char error[512]{};int result=initialize(fg,ll,(root/L"MFGUnlocker.payload.dll").c_str(),device.Get(),3,error,sizeof(error));
        printf("MFG initialize=%d (%s)\n",result,error);if(result)throw std::runtime_error("MFG initialization");
    }
#define FG(name) auto name=load<decltype(&::name)>(fg,#name)
#define LL(name) auto name=load<decltype(&::name)>(ll,#name)
    FG(xefgSwapChainD3D12CreateContext);FG(xefgSwapChainGetProperties);FG(xefgSwapChainD3D12InitFromSwapChainDesc);
    FG(xefgSwapChainD3D12GetSwapChainPtr);FG(xefgSwapChainSetLoggingCallback);FG(xefgSwapChainSetLatencyReduction);
    FG(xefgSwapChainSetNumInterpolatedFrames);FG(xefgSwapChainSetEnabled);FG(xefgSwapChainSetPresentId);
    FG(xefgSwapChainTagFrameConstants);FG(xefgSwapChainD3D12TagFrameResource);FG(xefgSwapChainGetLastPresentStatus);FG(xefgSwapChainDestroy);
    LL(xellD3D12CreateContext);LL(xellSetSleepMode);LL(xellSleep);LL(xellAddMarkerData);LL(xellDestroyContext);
    xell_context_handle_t latency{};xe(xellD3D12CreateContext(device.Get(),&latency),"XeLL create");
    xell_sleep_params_t sleep{};sleep.bLowLatencyMode=1;xe(xellSetSleepMode(latency,&sleep),"XeLL sleep mode");
    xefg_swapchain_handle_t context{};xe(xefgSwapChainD3D12CreateContext(device.Get(),&context),"XeFG create");
    xefg_swapchain_properties_t props{};xe(xefgSwapChainGetProperties(context,&props),"properties");
    printf("Max interpolated=%u\n",props.maxSupportedInterpolations);
    if(props.maxSupportedInterpolations!=(mfg?3u:1u))throw std::runtime_error("unexpected capacity");
    xe(xefgSwapChainSetLoggingCallback(context,XEFG_SWAPCHAIN_LOGGING_LEVEL_WARNING,sdklog,nullptr),"logging");
    xe(xefgSwapChainSetLatencyReduction(context,latency),"latency attach");
    D3D12_COMMAND_QUEUE_DESC qd{};ComPtr<ID3D12CommandQueue> queue;hr(device->CreateCommandQueue(&qd,IID_PPV_ARGS(&queue)),"queue");
    ComPtr<ID3D12CommandAllocator> allocator;hr(device->CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT,IID_PPV_ARGS(&allocator)),"allocator");
    ComPtr<ID3D12GraphicsCommandList> list;hr(device->CreateCommandList(0,D3D12_COMMAND_LIST_TYPE_DIRECT,allocator.Get(),nullptr,IID_PPV_ARGS(&list)),"list");
    hr(list->Close(),"initial list close");
    ComPtr<ID3D12Fence> fence;hr(device->CreateFence(0,D3D12_FENCE_FLAG_NONE,IID_PPV_ARGS(&fence)),"fence");
    HANDLE event=CreateEventW(nullptr,FALSE,FALSE,nullptr);UINT64 tick=0;
    auto wait=[&]{hr(queue->Signal(fence.Get(),++tick),"signal");hr(fence->SetEventOnCompletion(tick,event),"wait registration");if(WaitForSingleObject(event,20000)!=WAIT_OBJECT_0)throw std::runtime_error("GPU timeout");};
    WNDCLASSW wc{};wc.lpfnWndProc=DefWindowProcW;wc.hInstance=GetModuleHandleW(nullptr);wc.lpszClassName=L"LarpXeSSProbe";RegisterClassW(&wc);
    HWND window=CreateWindowExW(0,wc.lpszClassName,L"XeSS GPU validation",WS_OVERLAPPEDWINDOW,0,0,W,H,nullptr,nullptr,wc.hInstance,nullptr);
    if(!window)throw std::runtime_error("window");
    DXGI_SWAP_CHAIN_DESC1 desc{};desc.Width=W;desc.Height=H;desc.Format=DXGI_FORMAT_R8G8B8A8_UNORM;desc.SampleDesc.Count=1;
    desc.BufferUsage=DXGI_USAGE_RENDER_TARGET_OUTPUT;desc.BufferCount=3;desc.SwapEffect=DXGI_SWAP_EFFECT_FLIP_DISCARD;
    xefg_swapchain_d3d12_init_params_t init{};init.initFlags=XEFG_SWAPCHAIN_INIT_FLAG_INVERTED_DEPTH;
    init.maxInterpolatedFrames=mfg?3:1;init.uiMode=XEFG_SWAPCHAIN_UI_MODE_BACKBUFFER_HUDLESS;
    xe(xefgSwapChainD3D12InitFromSwapChainDesc(context,window,&desc,nullptr,queue.Get(),factory.Get(),&init),"XeFG initialize");
    const bool latencyTest=argc>3 && std::wstring(argv[3])==L"latency";
    const bool pacing=argc>3 && (std::wstring(argv[3])==L"pacing" || latencyTest);
    using PacedCount=uint64_t(*)(); PacedCount pacedCount{};
    if(pacing){
        using Register=int(*)(void*,ID3D12Device*,char*,uint32_t);
        auto registerPacing=load<Register>(helper,"LarpXeMfgRegisterPacing");
        pacedCount=load<PacedCount>(helper,"LarpXeMfgPacedCount");
        char error[512]{};
        const auto result=registerPacing(context,device.Get(),error,sizeof(error));
        printf("Pacing registration=%d (%s)\n",result,error);
        if(result)throw std::runtime_error("pacing registration");
    }
    ComPtr<IDXGISwapChain3> chain;xe(xefgSwapChainD3D12GetSwapChainPtr(context,IID_PPV_ARGS(&chain)),"swapchain pointer");
    struct Texture {ComPtr<ID3D12Resource> gpu,upload;D3D12_PLACED_SUBRESOURCE_FOOTPRINT footprint{};void* mapped{};};
    auto texture=[&](DXGI_FORMAT format){
        Texture t;D3D12_RESOURCE_DESC d{};d.Dimension=D3D12_RESOURCE_DIMENSION_TEXTURE2D;d.Width=W;d.Height=H;d.DepthOrArraySize=d.MipLevels=d.SampleDesc.Count=1;d.Format=format;
        D3D12_HEAP_PROPERTIES heap{};heap.Type=D3D12_HEAP_TYPE_DEFAULT;
        hr(device->CreateCommittedResource(&heap,D3D12_HEAP_FLAG_NONE,&d,D3D12_RESOURCE_STATE_COPY_DEST,nullptr,IID_PPV_ARGS(&t.gpu)),"texture");
        UINT64 bytes{};device->GetCopyableFootprints(&d,0,1,0,&t.footprint,nullptr,nullptr,&bytes);
        heap.Type=D3D12_HEAP_TYPE_UPLOAD;d.Dimension=D3D12_RESOURCE_DIMENSION_BUFFER;d.Width=bytes;d.Height=d.DepthOrArraySize=d.MipLevels=1;d.Format=DXGI_FORMAT_UNKNOWN;d.Layout=D3D12_TEXTURE_LAYOUT_ROW_MAJOR;
        hr(device->CreateCommittedResource(&heap,D3D12_HEAP_FLAG_NONE,&d,D3D12_RESOURCE_STATE_GENERIC_READ,nullptr,IID_PPV_ARGS(&t.upload)),"upload");
        hr(t.upload->Map(0,nullptr,&t.mapped),"map");return t;
    };
    auto color=texture(DXGI_FORMAT_R8G8B8A8_UNORM),depth=texture(DXGI_FORMAT_R32_FLOAT),motion=texture(DXGI_FORMAT_R32G32_FLOAT);
    UINT id=0;bool all=true;
    // Exercise the same off/count/enable transitions used by the F10 controls,
    // in both directions, while keeping one live proxy swap chain.
    const std::vector<UINT> counts = mfg ? std::vector<UINT>{1,3,0,2,1,0,3} : std::vector<UINT>{1,0,1};
    for(UINT n : counts){
        auto pacedBefore=pacedCount?pacedCount():0;
        xe(xefgSwapChainSetEnabled(context,0),"disable before switch");
        if(n) { xe(xefgSwapChainSetNumInterpolatedFrames(context,n),"set frame count");xe(xefgSwapChainSetEnabled(context,1),"enable"); }
        UINT histogram[8]{},errors=0;
        std::future<void> nextInput;
        auto beginInput=[&](UINT frameId){
            return std::async(std::launch::async,[&,frameId]{
                xe(xellSleep(latency,frameId),"update-thread sleep");
                xe(xellAddMarkerData(latency,frameId,XELL_SIMULATION_START),"update-thread simulation start");
            });
        };
        for(UINT frame=0;frame<36;++frame,++id){
            // SDK output is asynchronous. Discard the same four warm-up
            // batches used by the output histogram before checking pacing.
            if(frame==4 && pacedCount)pacedBefore=pacedCount();
            if(latencyTest){
                if(!nextInput.valid())nextInput=beginInput(id);
                nextInput.get();
            }else{
                xe(xellSleep(latency,id),"sleep");
                xe(xellAddMarkerData(latency,id,XELL_SIMULATION_START),"simulation start");
            }
            for(UINT y=0;y<H;++y)for(UINT x=0;x<W;++x){
                auto* c=static_cast<unsigned char*>(color.mapped)+y*color.footprint.Footprint.RowPitch+x*4;
                UINT shifted=(x+W-(id*3)%W)%W;bool bright=((shifted/32)^(y/32))&1;
                c[0]=bright?220:30;c[1]=static_cast<unsigned char>(shifted%256);c[2]=bright?70:180;c[3]=255;
                auto* d=reinterpret_cast<float*>(static_cast<unsigned char*>(depth.mapped)+y*depth.footprint.Footprint.RowPitch)+x;*d=0.5f;
                auto* m=reinterpret_cast<float*>(static_cast<unsigned char*>(motion.mapped)+y*motion.footprint.Footprint.RowPitch)+x*2;m[0]=-3.0f;m[1]=0;
            }
            xe(xellAddMarkerData(latency,id,XELL_SIMULATION_END),"simulation end");
            // Sleep for the next input concurrently with this frame's
            // submission/Present. No application lock spans the SDK wait.
            if(latencyTest && frame+1<36)nextInput=beginInput(id+1);
            xe(xellAddMarkerData(latency,id,XELL_RENDERSUBMIT_START),"submit start");
            hr(allocator->Reset(),"allocator reset");hr(list->Reset(allocator.Get(),nullptr),"list reset");
            for(Texture* t:{&color,&depth,&motion}){
                if(id){auto b=transition(t->gpu.Get(),t==&color?D3D12_RESOURCE_STATE_COPY_SOURCE:D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,D3D12_RESOURCE_STATE_COPY_DEST);list->ResourceBarrier(1,&b);}
                D3D12_TEXTURE_COPY_LOCATION src{},dst{};src.pResource=t->upload.Get();src.Type=D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT;src.PlacedFootprint=t->footprint;dst.pResource=t->gpu.Get();dst.Type=D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX;
                list->CopyTextureRegion(&dst,0,0,0,&src,nullptr);auto b=transition(t->gpu.Get(),D3D12_RESOURCE_STATE_COPY_DEST,t==&color?D3D12_RESOURCE_STATE_COPY_SOURCE:D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE);list->ResourceBarrier(1,&b);
            }
            ComPtr<ID3D12Resource> back;hr(chain->GetBuffer(chain->GetCurrentBackBufferIndex(),IID_PPV_ARGS(&back)),"backbuffer");
            auto b=transition(back.Get(),D3D12_RESOURCE_STATE_PRESENT,D3D12_RESOURCE_STATE_COPY_DEST);list->ResourceBarrier(1,&b);list->CopyResource(back.Get(),color.gpu.Get());
            auto tag=[&](xefg_swapchain_resource_type_t kind,Texture& t,D3D12_RESOURCE_STATES state){xefg_swapchain_d3d12_resource_data_t data{};data.type=kind;data.validity=XEFG_SWAPCHAIN_RV_ONLY_NOW;data.resourceSize={W,H};data.pResource=t.gpu.Get();data.incomingState=state;xe(xefgSwapChainD3D12TagFrameResource(context,list.Get(),id,&data),"tag resource");};
            tag(XEFG_SWAPCHAIN_RES_DEPTH,depth,D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE);tag(XEFG_SWAPCHAIN_RES_MOTION_VECTOR,motion,D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE);tag(XEFG_SWAPCHAIN_RES_HUDLESS_COLOR,color,D3D12_RESOURCE_STATE_COPY_SOURCE);
            xefg_swapchain_frame_constant_data_t constants{};for(UINT j=0;j<16;j+=5)constants.viewMatrix[j]=constants.projectionMatrix[j]=1;
            constants.motionVectorScaleX=constants.motionVectorScaleY=1;constants.resetHistory=(frame==0);constants.frameRenderTime=33.333f;
            xe(xefgSwapChainTagFrameConstants(context,id,&constants),"tag constants");
            b=transition(back.Get(),D3D12_RESOURCE_STATE_COPY_DEST,D3D12_RESOURCE_STATE_PRESENT);list->ResourceBarrier(1,&b);hr(list->Close(),"list close");
            ID3D12CommandList* lists[]={list.Get()};queue->ExecuteCommandLists(1,lists);
            xe(xellAddMarkerData(latency,id,XELL_RENDERSUBMIT_END),"submit end");xe(xefgSwapChainSetPresentId(context,id),"present ID");
            xe(xellAddMarkerData(latency,id,XELL_PRESENT_START),"present start");hr(chain->Present(0,0),"present");xe(xellAddMarkerData(latency,id,XELL_PRESENT_END),"present end");
            xefg_swapchain_present_status_t status{};xe(xefgSwapChainGetLastPresentStatus(context,&status),"present status");
            if(frame>=4){if(status.framesPresented<8)++histogram[status.framesPresented];if(status.frameGenResult<0)++errors;}
            wait();
        }
        if(latencyTest)printf("XeLL two-thread input/submit overlap passed at %ux\n",n+1);
        printf("%ux: output histogram",n+1);for(UINT j=0;j<8;++j)if(histogram[j])printf(" %u=%u",j,histogram[j]);printf("; generation errors=%u\n",errors);
        all &= histogram[n+1]==32 && errors==0;
        if(pacedCount){
            const auto added=pacedCount()-pacedBefore;
            printf("extra pacing calls=%llu at %ux\n",static_cast<unsigned long long>(added),n+1);
            all &= n>1 ? added>0 : added==0;
        }
    }
    if(argc>3 && std::wstring(argv[3])==L"process-exit") {
        printf("%s: process exit with live SDK contexts\n",all?"PASS":"FAIL");fflush(stdout);fflush(stderr);
        ExitProcess(all?0:1);
    }
    xe(xefgSwapChainSetEnabled(context,0),"disable");wait();chain.Reset();
    xe(xefgSwapChainDestroy(context),"XeFG destroy");xe(xellDestroyContext(latency),"XeLL destroy");
    ComPtr<ID3D12InfoQueue> info;
    if(SUCCEEDED(device.As(&info))){
        for(UINT64 i=0;i<info->GetNumStoredMessages();++i){
            SIZE_T size=0;info->GetMessage(i,nullptr,&size);std::vector<unsigned char> storage(size);
            auto* message=reinterpret_cast<D3D12_MESSAGE*>(storage.data());info->GetMessage(i,message,&size);
            if(message->Severity<=D3D12_MESSAGE_SEVERITY_ERROR){puts(message->pDescription);all=false;}
        }
    }
    if(shutdown && shutdown())throw std::runtime_error("model restore");
    DestroyWindow(window);CloseHandle(event);puts(all?"PASS: actual GPU generation and requested counts":"FAIL: generated counts did not match");return all?0:1;
 }catch(const std::exception& e){printf("FAIL: %s\n",e.what());fflush(stdout);return 1;}
}
