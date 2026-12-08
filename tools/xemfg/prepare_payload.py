"""Generate resource metadata from the verified MFG Unlocker 1.7.3 distribution.

The DLL is loaded as data only; its hooks and standalone host never execute.
No Intel runtime or shader bytes are modified on disk.
"""
import ctypes
from ctypes import wintypes as w
import hashlib
from pathlib import Path
import sys

EXPECTED_DLL = 'ae31d1d40ad47c017e7a61c94b40ee828475ebc544bf4a84711c70b7fa46db7c'
EXPECTED_MANIFEST = 'd74bd783d29280ed372653701ce9b0395362e381faace1213206e0bdd9bfc9e5'
root = Path(__file__).resolve().parent
payload = Path(sys.argv[1]).resolve()
assert hashlib.sha256(payload.read_bytes()).hexdigest() == EXPECTED_DLL, 'Unexpected MFG payload'
kernel = ctypes.WinDLL('kernel32', use_last_error=True)
kernel.LoadLibraryExW.argtypes = [w.LPCWSTR, w.HANDLE, w.DWORD]
kernel.LoadLibraryExW.restype = w.HMODULE
kernel.FindResourceW.argtypes = [w.HMODULE, w.LPCWSTR, w.LPCWSTR]
kernel.FindResourceW.restype = w.HANDLE
kernel.LoadResource.argtypes = [w.HMODULE, w.HANDLE]
kernel.LoadResource.restype = w.HANDLE
kernel.LockResource.argtypes = [w.HANDLE]
kernel.LockResource.restype = ctypes.c_void_p
kernel.SizeofResource.argtypes = [w.HMODULE, w.HANDLE]
kernel.SizeofResource.restype = w.DWORD
module = kernel.LoadLibraryExW(str(payload), None, 2)
assert module

def read(rid):
    res = kernel.FindResourceW(module, ctypes.cast(rid, w.LPCWSTR), ctypes.cast(10, w.LPCWSTR))
    if not res:
        return None
    return ctypes.string_at(kernel.LockResource(kernel.LoadResource(module, res)), kernel.SizeofResource(module, res))

resources = {i: data for i in range(7000, 7055) if (data := read(i)) is not None}
hashes = {hashlib.sha256(data).hexdigest(): (rid, len(data)) for rid, data in resources.items()}
manifest = next(data for data in resources.values() if hashlib.sha256(data).hexdigest() == EXPECTED_MANIFEST)
rows = [('programs/programs.tsv', EXPECTED_MANIFEST)]
rows += [(f'programs/{key}.dxil', digest) for key, digest in (line.split('\t') for line in manifest.decode('ascii').splitlines())]
assert len(rows) == 55
out = root / 'generated'
out.mkdir(exist_ok=True)

def header(name, rows):
    text = ['#pragma once', '#include "runtime_payload.h"', 'namespace xess_payload::embedded {', f'inline constexpr Asset {name}[] = {{']
    for rid, filename, digest, size in rows:
        text.append(f'    {{{rid}, "{filename}", "{digest}", {size}}},')
    text += ['};', '}']
    (out / f'embedded_xess_{name}.generated.h').write_text('\n'.join(text)+'\n', encoding='utf-8')

header('programs', [(hashes[digest][0], name, digest, hashes[digest][1]) for name, digest in rows])
# Upstream calls this array `assets`.
p = out / 'embedded_xess_programs.generated.h'
p.write_text(p.read_text().replace('Asset programs[]', 'Asset assets[]'), encoding='utf-8')
shaders = [('splat_motion_aware', '43ccfe670409fd807b604b870674012958fbb4067305a449304ee91ab6154f3f'), ('splat_motion_aware_inverted', '6c9bf4b59956c7fec3d764ffe6520e7aec3e6137553b9fca0ba65ecdd7642ce8'), ('unet_3ed03daf', '9900c30febf95bfa81b4da1178e5773863116beba4d3f032897da4254b6d8926'), ('unet_748b0baf', 'e78063f97ad2c0913412f07589cd17d0f2a6ebeeb6edd70647a69cca6b6a02bf'), ('unet_cb391582', '7a29fbf311cd8dee5b8c1cfdadf31ee983092a512cf9c10845a079b457eb62a9'), ('unet_aa016078', 'ce847b58086ce7e9d25f7d8b90e989247cd4582226506d9552112f1ef4130643'), ('unet_efbe3788', 'efa8da5ef5f90c62b789b0fed8e77e2ce043e558d164cc552ca7fb9127cedb00')]
rows = []
for rid, shader in enumerate(shaders, 7100):
    name, digest = shader
    data = read(rid)
    assert data and hashlib.sha256(data).hexdigest() == digest, name
    rows.append((rid, f'shaders/{name}.dxil', digest, len(data)))
header('shaders', rows)
print('Verified 54 MFG programs and 7 shader replacements; generated metadata only.')
