#pragma once
// Isolated, exact-provider XeSS capability experiment. No on-disk provider edits.
#include "../xess_mod.h"
#include "../runtime_layout.h"
#include "../../sha256_util.h"
#include <windows.h>
#include <bcrypt.h>
#include <d3d12.h>
#include <dxgi1_6.h>
#include <wrl/client.h>
#include <xefg_swapchain_d3d12.h>
#include <xell_d3d12.h>
#include <array>
#include <cstdio>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <mutex>
#include <stdexcept>
#include <string>
#include <vector>
using Microsoft::WRL::ComPtr;

static std::string escape(const std::string& s) {
    std::string out;
    for (unsigned char c : s) {
        if (c == '"' || c == '\\') { out += '\\'; out += char(c); }
        else if (c == '\n') out += "\\n";
        else if (c == '\r') out += "\\r";
        else if (c == '\t') out += "\\t";
        else if (c >= 32) out += char(c);
    }
    return out;
}
static void logEvent(const char* stage, const std::string& fields = "") {
    xess_mod::WriteLog(stage, fields);
}
static std::string sha256(const std::filesystem::path& path) {
    std::ifstream f(path, std::ios::binary);
    if (!f) throw std::runtime_error("hash_open");
    sha256_util::Hasher hasher;
    std::array<char, 65536> buf{};
    bool okay = true;
    while (okay && f) {
        f.read(buf.data(), buf.size());
        if (f.gcount()) okay = hasher.Update(buf.data(), size_t(f.gcount()));
    }
    sha256_util::Digest digest{};
    if (!okay || f.bad() || !hasher.Finish(digest)) throw std::runtime_error("hash_failed");
    return sha256_util::LowerHex(digest);
}
