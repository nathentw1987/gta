use std::ffi::c_void;

use larp_hle::modules::xmem::{
    XMemAllocatePhysicalPages, XMemFreePhysicalPages, XMemMapPhysicalPages,
    XMemMapPhysicalPagesScatter, XMemVirtualAlloc,
};
use windows_sys::Win32::Foundation::{ERROR_INVALID_PARAMETER, GetLastError};
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_PRESERVE_PLACEHOLDER, MEM_RELEASE, MEM_REPLACE_PLACEHOLDER, MEM_RESERVE,
    MEMORY_BASIC_INFORMATION, PAGE_GUARD, PAGE_NOACCESS, PAGE_READONLY, PAGE_READWRITE,
    VirtualFree, VirtualQuery,
};

const PAGE: usize = 64 << 10;
const CLUSTER: usize = 2 << 20;
const PAGES_PER_CLUSTER: usize = CLUSTER / PAGE;
const PAGE_COUNT: usize = 2 * PAGES_PER_CLUSTER;
const XMEM_CPU: u64 = 1;
const XMEM_MAPPABLE: u64 = 0x20;
const XMEM_2MB_CLUSTERS: u64 = 0x2000_0000;
const MEM_2MB_PAGES: u32 = 0x2000_0000;
const MEM_64K_PAGES: u32 = 0x2040_0000;

fn allocate<const N: usize>(flags: u64) -> [usize; N] {
    let mut pages = [0; N];
    let mut n = N;
    assert_ne!(XMemAllocatePhysicalPages(flags, &mut n, pages.as_mut_ptr()), 0);
    assert_eq!(n, N);
    pages
}

fn query(at: *mut c_void) -> MEMORY_BASIC_INFORMATION {
    let mut info = MEMORY_BASIC_INFORMATION::default();
    // SAFETY: `info` is room for the complete result; the address is only queried.
    assert_ne!(unsafe { VirtualQuery(at, &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) }, 0);
    info
}

fn release_placeholder(at: *mut c_void, len: usize) {
    let mut base = at as usize;
    while base < at as usize + len {
        let info = query(base as *mut c_void);
        assert_eq!(info.State, MEM_RESERVE);
        assert_eq!(info.AllocationBase as usize, base);
        // SAFETY: mapping was removed; `base` begins a whole host placeholder.
        assert_ne!(unsafe { VirtualFree(base as *mut c_void, 0, MEM_RELEASE) }, 0);
        base += info.RegionSize;
    }
}

#[test]
fn supports_cluster_heads_and_preserves_xmem_alias_protection() {
    let ordinary = allocate::<1>(XMEM_CPU);
    let mut bad = [usize::MAX; PAGES_PER_CLUSTER + 1];
    let mut requested = bad.len();
    let invalid = XMemAllocatePhysicalPages(XMEM_2MB_CLUSTERS, &mut requested, bad.as_mut_ptr());
    assert_eq!((invalid, unsafe { GetLastError() }, requested), (0, ERROR_INVALID_PARAMETER, 0));
    assert_eq!(bad, [usize::MAX; PAGES_PER_CLUSTER + 1]);

    let pages = allocate::<PAGE_COUNT>(XMEM_2MB_CLUSTERS);
    let frames = PAGE / (4 << 10);
    assert_eq!(pages[0] % (frames * PAGES_PER_CLUSTER), 0);
    assert_eq!(pages[PAGES_PER_CLUSTER] % (frames * PAGES_PER_CLUSTER), 0);
    assert!(pages.windows(2).all(|p| p[1] - p[0] == frames));

    let reserve = |size, kind, protect| {
        let at = XMemVirtualAlloc(std::ptr::null_mut(), size, MEM_RESERVE | kind, XMEM_CPU | XMEM_MAPPABLE, protect);
        assert!(!at.is_null());
        at
    };
    let small = reserve(2 * CLUSTER, MEM_64K_PAGES, PAGE_READWRITE);
    // A partial page for a null base rounds to the full native page size.
    let large = reserve(CLUSTER + 1, MEM_2MB_PAGES, PAGE_READONLY);
    assert_eq!(large as usize % CLUSTER, 0);
    assert_eq!(query(large).RegionSize, 2 * CLUSTER);
    let second = large.wrapping_byte_add(CLUSTER);
    let unaligned = large.wrapping_byte_add(PAGE);

    // First expose one frame at a non-corresponding 64 KiB slot. This must
    // not break the later clustered alias of that physical allocation.
    let last = small;
    assert_ne!(XMemMapPhysicalPagesScatter(&last, 1, &pages[PAGE_COUNT - 1]), 0);
    // SAFETY: `last` is the writable first byte of a mapped 64 KiB frame.
    unsafe { last.cast::<u8>().write(0xf0) };
    let reversed = [pages[PAGES_PER_CLUSTER], pages[0]];
    assert_eq!(XMemMapPhysicalPages(large, reversed.len(), reversed.as_ptr()), large);
    // SAFETY: the clustered mapping includes all 32 frames, not just the head.
    assert_eq!(unsafe { large.cast::<u8>().add(CLUSTER - PAGE).read() }, 0xf0);

    assert_eq!(XMemMapPhysicalPages(small, pages.len(), pages.as_ptr()), small);
    let bytes = small.cast::<u8>();
    let alias = large.cast::<u8>();
    for (i, _) in pages.iter().enumerate() {
        // SAFETY: both successful mappings cover all 4 MiB.
        unsafe {
            bytes.add((i + 1) * PAGE - 1).write(i as u8);
            let other = (i + PAGES_PER_CLUSTER) % PAGE_COUNT;
            assert_eq!(alias.add((other + 1) * PAGE - 1).read(), i as u8);
        }
    }
    for at in [large, second] {
        let info = query(at);
        assert_eq!((info.State, info.Protect), (MEM_COMMIT, PAGE_READONLY));
    }

    assert!(XMemMapPhysicalPages(large, 1, ordinary.as_ptr()).is_null());
    assert!(XMemMapPhysicalPages(large, 1, &pages[1]).is_null());
    let ordered = [pages[0], pages[PAGES_PER_CLUSTER]];
    assert_eq!(XMemMapPhysicalPages(large, 2, ordered.as_ptr()), large);
    assert!(XMemMapPhysicalPages(unaligned, 1, reversed.as_ptr()).is_null());
    assert!(XMemMapPhysicalPages(second, 2, reversed.as_ptr()).is_null());
    assert_eq!(XMemMapPhysicalPagesScatter(&large, 1, reversed.as_ptr()), 0);
    assert_eq!(query(large).Protect, PAGE_READONLY);

    assert_eq!(XMemMapPhysicalPages(large, 1, std::ptr::null()), large);
    assert_eq!(query(large).State, MEM_RESERVE);
    assert_eq!(query(second).Protect, PAGE_READONLY);
    // SAFETY: the second 2 MiB mapping was not unmapped.
    assert_eq!(unsafe { second.cast::<u8>().add(PAGE - 1).read() }, PAGES_PER_CLUSTER as u8);
    assert_eq!(XMemMapPhysicalPages(large, 1, reversed.as_ptr()), large);

    assert_ne!(XMemFreePhysicalPages(1, &pages[PAGE_COUNT - 1]), 0);
    assert!(XMemMapPhysicalPages(large, 1, reversed.as_ptr()).is_null());
    assert_eq!(query(large).Protect, PAGE_READONLY);
    assert_eq!(XMemMapPhysicalPages(large, 2, std::ptr::null()), large);
    assert_eq!(XMemMapPhysicalPages(small, pages.len(), std::ptr::null()), small);
    release_placeholder(large, 2 * CLUSTER);
    release_placeholder(small, 2 * CLUSTER);
    assert_ne!(XMemFreePhysicalPages(pages.len() - 1, pages.as_ptr()), 0);
    assert_ne!(XMemFreePhysicalPages(ordinary.len(), ordinary.as_ptr()), 0);
}

#[test]
fn placeholder_subrange_replacement_preserves_trailing_tail_metadata() {
    let clustered = allocate::<PAGES_PER_CLUSTER>(XMEM_2MB_CLUSTERS);
    let ordinary = allocate::<1>(XMEM_CPU);

    // Reserve a 3-cluster (6 MiB) clustered read-only range.
    let outer = XMemVirtualAlloc(
        std::ptr::null_mut(),
        3 * CLUSTER,
        MEM_RESERVE | MEM_2MB_PAGES,
        XMEM_CPU | XMEM_MAPPABLE,
        PAGE_READONLY,
    );
    assert!(!outer.is_null());
    let mid = outer.wrapping_byte_add(CLUSTER);
    let tail = outer.wrapping_byte_add(2 * CLUSTER);

    // Split the middle 2 MiB and replace it with a 64 KiB read-write sub-reservation.
    // SAFETY: `mid` is a 2 MiB interior sub-range of the `outer` placeholder.
    assert_ne!(unsafe { VirtualFree(mid, CLUSTER, MEM_RELEASE | MEM_PRESERVE_PLACEHOLDER) }, 0);
    assert_eq!(
        XMemVirtualAlloc(
            mid,
            CLUSTER,
            MEM_REPLACE_PLACEHOLDER | MEM_64K_PAGES,
            XMEM_CPU | XMEM_MAPPABLE,
            PAGE_READWRITE,
        ),
        mid
    );

    // The trailing tail must still carry the outer reservation's clustered + read-only metadata.
    assert_eq!(XMemMapPhysicalPages(tail, 1, &clustered[0]), tail);
    let tail_info = query(tail);
    assert_eq!((tail_info.State, tail_info.Protect), (MEM_COMMIT, PAGE_READONLY));

    // The replaced middle sub-range uses its own 64 KiB read-write metadata.
    assert_eq!(XMemMapPhysicalPages(mid, 1, &ordinary[0]), mid);
    let mid_info = query(mid);
    assert_eq!((mid_info.State, mid_info.Protect), (MEM_COMMIT, PAGE_READWRITE));
    // SAFETY: `mid` is mapped read-write.
    unsafe { mid.cast::<u8>().write(0x5a) };
    assert_eq!(unsafe { mid.cast::<u8>().read() }, 0x5a);

    // The leading prefix also retains the outer reservation's clustered + read-only metadata.
    assert_eq!(XMemMapPhysicalPages(outer, 1, &clustered[0]), outer);
    let head_info = query(outer);
    assert_eq!((head_info.State, head_info.Protect), (MEM_COMMIT, PAGE_READONLY));

    assert_eq!(XMemMapPhysicalPages(outer, 1, std::ptr::null()), outer);
    assert_eq!(XMemMapPhysicalPages(mid, 1, std::ptr::null()), mid);
    assert_eq!(XMemMapPhysicalPages(tail, 1, std::ptr::null()), tail);
    release_placeholder(outer, 3 * CLUSTER);
    assert_ne!(XMemFreePhysicalPages(clustered.len(), clustered.as_ptr()), 0);
    assert_ne!(XMemFreePhysicalPages(ordinary.len(), ordinary.as_ptr()), 0);
}

#[test]
fn noaccess_and_guard_protections_map_with_sanitized_view_protection() {
    let page = allocate::<1>(XMEM_CPU);

    for (asked, expected) in [
        (0u32, PAGE_READWRITE),
        (PAGE_NOACCESS, PAGE_READWRITE),
        (PAGE_READWRITE | PAGE_GUARD, PAGE_READWRITE),
        (PAGE_READONLY | PAGE_GUARD, PAGE_READONLY),
    ] {
        let at = XMemVirtualAlloc(
            std::ptr::null_mut(),
            PAGE,
            MEM_RESERVE | MEM_64K_PAGES,
            XMEM_CPU | XMEM_MAPPABLE,
            asked,
        );
        assert!(!at.is_null(), "reserve failed for protect={asked:#x}");
        assert_eq!(
            XMemMapPhysicalPages(at, 1, page.as_ptr()),
            at,
            "MapViewOfFile3 failed for asked protect={asked:#x}"
        );
        let info = query(at);
        assert_eq!(
            (info.State, info.Protect),
            (MEM_COMMIT, expected),
            "unexpected view protection for asked={asked:#x}"
        );
        assert_eq!(XMemMapPhysicalPages(at, 1, std::ptr::null()), at);
        release_placeholder(at, PAGE);
    }

    assert_ne!(XMemFreePhysicalPages(page.len(), page.as_ptr()), 0);
}

#[test]
fn misaligned_explicit_clustered_base_is_rejected_without_claiming_lower_range() {
    let ordinary = allocate::<1>(XMEM_CPU);

    // Reserve a 2 MiB-aligned 4 MiB placeholder and keep the lower 2 MiB as a
    // 64 KiB read-write reservation.
    let outer = XMemVirtualAlloc(
        std::ptr::null_mut(),
        2 * CLUSTER,
        MEM_RESERVE | MEM_2MB_PAGES,
        XMEM_CPU | XMEM_MAPPABLE,
        PAGE_READONLY,
    );
    assert!(!outer.is_null());
    assert_eq!(outer as usize % CLUSTER, 0);
    // SAFETY: split the lower 2 MiB sub-range of `outer`.
    assert_ne!(unsafe { VirtualFree(outer, CLUSTER, MEM_RELEASE | MEM_PRESERVE_PLACEHOLDER) }, 0);
    assert_eq!(
        XMemVirtualAlloc(
            outer,
            CLUSTER,
            MEM_REPLACE_PLACEHOLDER | MEM_64K_PAGES,
            XMEM_CPU | XMEM_MAPPABLE,
            PAGE_READWRITE,
        ),
        outer
    );

    // A misaligned explicit base inside the lower 2 MiB must be rejected with
    // ERROR_INVALID_PARAMETER instead of rounding down to `outer`.
    let misaligned = outer.wrapping_byte_add(PAGE);
    for kind in [MEM_RESERVE | MEM_2MB_PAGES, MEM_REPLACE_PLACEHOLDER | MEM_2MB_PAGES] {
        let got = XMemVirtualAlloc(
            misaligned,
            CLUSTER,
            kind,
            XMEM_CPU | XMEM_MAPPABLE,
            PAGE_READONLY,
        );
        assert!(got.is_null(), "misaligned base must fail for kind={kind:#x}");
        // SAFETY: reading thread-local Win32 error set by `XMemVirtualAlloc`.
        assert_eq!(unsafe { GetLastError() }, ERROR_INVALID_PARAMETER);
    }

    // The lower 2 MiB reservation must still have its original 64 KiB read-write
    // metadata untouched.
    assert_eq!(XMemMapPhysicalPages(outer, 1, ordinary.as_ptr()), outer);
    let info = query(outer);
    assert_eq!((info.State, info.Protect), (MEM_COMMIT, PAGE_READWRITE));

    assert_eq!(XMemMapPhysicalPages(outer, 1, std::ptr::null()), outer);
    release_placeholder(outer, 2 * CLUSTER);
    assert_ne!(XMemFreePhysicalPages(ordinary.len(), ordinary.as_ptr()), 0);
}
