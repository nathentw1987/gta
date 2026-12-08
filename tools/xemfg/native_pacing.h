#pragma once
#include <windows.h>
#include <d3d12.h>
#include <string>
#include <cstdint>

// Only restores the SDK's existing software pacing for the second/third
// generated outputs. Model, camera, input queues and SDK deadlines stay intact.
namespace native_pacing {
bool Register(HMODULE provider, void* context, ID3D12Device* device, std::string& error) noexcept;
void Unregister(void* context) noexcept; // only after SDK context destruction
void Clear() noexcept; // after the caller has destroyed all SDK contexts
uint64_t Paced() noexcept;
}
