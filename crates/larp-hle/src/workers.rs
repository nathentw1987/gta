//! More worker threads for the title (`LARP_TITLE_WORKERS=<pool 0>,<pool 1>`, off by default), build
//! 1.0.2.1 only.
//!
//! At start the title makes four thread pools (`0x14221ee77`..`0x14221eea7`, each through
//! `0x14582cab0(index, config)`, which makes `config.threads` workers in `0x141ad0d60`). Their
//! configs are constants in `.rdata`, written for the console's 13 usable hardware threads, not
//! read from the host:
//!
//! | pool | config        | threads | priority |
//! |------|---------------|---------|----------|
//! | 0    | `0x146188d28` | 8       | 2        |
//! | 1    | `0x146188d40` | 5       | 2        |
//! | 3    | `0x146188d58` | 1       | 15       |
//! | 2    | `0x146188d70` | 1       | -2       |
//!
//! (`+0` queue size, `+4` threads, `+8` priority, `+0x10` a pointer to masks, none here.) The
//! switch writes pool 0's and pool 1's thread counts before the title runs. Whether the title's
//! job split uses the extra workers, and whether any of its code assumes 8 and 5, is what a run
//! shows: this is an experiment, off unless set.

/// The first 16 hex digits of build 1.0.2.1's BLAKE3 hash.
const BUILD_1_0_2_1: &str = "b99f876b74d4a77f";
/// The `threads` field of pool 0's and pool 1's configs, and what the build holds there.
const POOLS: [(usize, u32); 2] = [(0x0618_8d2c, 8), (0x0618_8d44, 5)];
/// Each worker's slot is its place in its pool (`0x141ad0e4f`), and a renderer table of per-slot
/// pointers (`0x14502fd30`, `[obj + slot*8 + 0x188]`) has 8: a ninth worker reads past it.
const MAX: u32 = 8;
/// `mov r8d, <size>` that sizes the per-thread context pool, its element and the count we give it.
const CONTEXT_POOL_SIZE: usize = 0x028c_2487;
/// `lea rdx, [array]` that gives the pool its memory.
const CONTEXT_POOL_LEA: usize = 0x028c_24c3;
const CONTEXT: u32 = 0x10030;
const CONTEXTS: u32 = 32;

/// `"8,6"` -> `[8, 6]`; each 1 to [`MAX`].
fn parse(v: &str) -> Option<[u32; 2]> {
    let mut it = v.split(',').map(|s| s.trim().parse::<u32>().ok().filter(|n| (1..=MAX).contains(n)));
    let out = [it.next()??, it.next()??];
    it.next().is_none().then_some(out)
}

/// Sets the two pools' thread counts when `LARP_TITLE_WORKERS` asks.
///
/// # Safety
/// `base` is the mapped title image whose BLAKE3 hash is `hash`, and no title thread runs yet.
pub unsafe fn install(hash: &str, base: usize) {
    let Ok(v) = std::env::var("LARP_TITLE_WORKERS") else { return };
    let Some(counts) = parse(&v) else {
        tracing::warn!(value = %v, "LARP_TITLE_WORKERS: two counts 1 to {MAX}, as 8,8; left as the title has them");
        return;
    };
    if !hash.starts_with(BUILD_1_0_2_1) {
        tracing::warn!("LARP_TITLE_WORKERS: not build 1.0.2.1, left as the title has them");
        return;
    }
    // More workers take more per-thread contexts (0x10030 bytes each) from a pool made for 16
    // (`0x1428c2487: mov r8d, 100300h`, 16 x 0x10030; `0x1415dbea0` stops the title with `int3`
    // when it is empty): 32.
    // Its memory is a 16-slot array in `.data` (`0x1478f6a50`, only `0x1428c24c3: lea rdx, [..]`
    // names it), so the pool moves to a buffer of ours the `lea` reaches.
    let len = (CONTEXT * CONTEXTS) as usize;
    let Ok(buffer) = larp_loader::near_data(base + CONTEXT_POOL_LEA, len) else {
        tracing::warn!("LARP_TITLE_WORKERS: no room near the title for its context pool; left as the title has it");
        return;
    };
    let disp = i32::try_from(buffer as i64 - (base + CONTEXT_POOL_LEA + 7) as i64).expect("near_data is in reach");
    let mut lea = vec![0x48, 0x8d, 0x15];
    lea.extend(disp.to_le_bytes());
    let mut size = vec![0x41, 0xb8];
    size.extend((CONTEXT * CONTEXTS).to_le_bytes());
    // Every patch: where, what the build holds there, what goes in. All are checked before any is
    // written, so a build that differs anywhere is left whole.
    let mut patches: Vec<(usize, Vec<u8>, Vec<u8>)> = vec![
        (CONTEXT_POOL_LEA, vec![0x48, 0x8d, 0x15, 0x86, 0x45, 0x03, 0x05], lea),
        (CONTEXT_POOL_SIZE, vec![0x41, 0xb8, 0x00, 0x03, 0x10, 0x00], size),
    ];
    patches.extend(POOLS.into_iter().zip(counts).map(|((rva, was), now)| (rva, was.to_le_bytes().to_vec(), now.to_le_bytes().to_vec())));
    for (rva, expected, _) in &patches {
        // SAFETY: the caller's mapped image; a read of bytes the build has at a known address.
        let found = unsafe { std::slice::from_raw_parts((base + rva) as *const u8, expected.len()) };
        if found != expected.as_slice() {
            tracing::warn!(at = format_args!("{rva:#x}"), ?found, ?expected, "LARP_TITLE_WORKERS: not as expected; nothing changed");
            return;
        }
    }
    for (rva, expected, now) in &patches {
        // SAFETY: the caller's image, no title thread yet; checked above and again by `patch_bytes`.
        if let Err(e) = unsafe { larp_loader::callhook::patch_bytes(base + rva, expected, now) } {
            // Only a failed write can land here (the bytes matched): the title must not run half patched.
            panic!("LARP_TITLE_WORKERS: patch at {rva:#x} failed after the check ({e})");
        }
    }
    tracing::info!(contexts = CONTEXTS, at = format_args!("{buffer:#x}"), pools = ?counts, "title worker pools set; per-thread context pool moved and raised (LARP_TITLE_WORKERS)");
}

#[cfg(test)]
mod tests {
    #[test]
    fn parses_two_counts() {
        assert_eq!(super::parse("8,6"), Some([8, 6]));
        assert_eq!(super::parse(" 8 , 5 "), Some([8, 5]));
        for bad in ["", "12", "0,5", "9,5", "8,5,1", "a,5"] {
            assert_eq!(super::parse(bad), None, "{bad}");
        }
    }
}
