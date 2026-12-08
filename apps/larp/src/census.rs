//! Which imports do titles need, and which do we cover?
//!
//! A DLL the scan itself found as an image counts as one the title ships, so
//! imports from it are reported under `title` instead of `missing`: the loader
//! may satisfy them through `WithTitleDlls`. `funcs` is a distinct-symbol count
//! per DLL while `hle + host + title + missing` counts each distinct
//! `dll!symbol` once across all images, so the two do not reconcile.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::Result;
use larp_hle::{HleResolver, HostPolicy};
use larp_loader::Provenance;
use larp_pe::{ImageInfo, ImportModule};

#[derive(Default)]
struct DllStats {
    functions: BTreeSet<String>,
    hle: usize,
    host: usize,
    title: usize,
    missing: usize,
    images: BTreeSet<PathBuf>,
}

/// Counts one image's imports into `dlls`, classifying each `dll!symbol`.
///
/// `scanned_dlls` is the set of DLL names the scan found as images (see
/// `scanned_image_dlls`). A DLL in it is one the title ships, so its imports
/// are reported as `Provenance::Title` rather than a gap; the loader may
/// satisfy them through `WithTitleDlls` (`crates/larp-loader/src/windows.rs`),
/// which additionally requires the export to exist.
fn count_image(
    resolver: &HleResolver,
    scanned_dlls: &BTreeSet<String>,
    path: &Path,
    dlls: &mut BTreeMap<String, DllStats>,
    missing: &mut BTreeMap<(String, String), BTreeSet<PathBuf>>,
    info: &ImageInfo,
) {
    for module in info.imports.iter().chain(&info.delay_imports) {
        let key = module.dll.to_ascii_lowercase();
        let stats = dlls.entry(key.clone()).or_default();
        stats.images.insert(path.to_path_buf());
        for e in &module.entries {
            let class = classify_import(resolver, &module.dll, &e.symbol, scanned_dlls);
            if class.is_none() {
                missing
                    .entry((key.clone(), e.symbol.to_string()))
                    .or_default()
                    .insert(path.to_path_buf());
            }
            // Count each dll!function once across all images.
            if stats.functions.insert(e.symbol.to_string()) {
                match class {
                    Some(Provenance::Hle) => stats.hle += 1,
                    Some(Provenance::Host) => stats.host += 1,
                    Some(Provenance::Title) => stats.title += 1,
                    None => stats.missing += 1,
                }
            }
        }
    }
}

/// Where one `dll!symbol` import comes from, given the resolver's answer and
/// the DLL names present in the scanned set.
fn classify_import(
    resolver: &HleResolver,
    dll: &str,
    symbol: &larp_pe::ImportSymbol,
    scanned_dlls: &BTreeSet<String>,
) -> Option<Provenance> {
    if let Some(class) = resolver.classify(dll, symbol) {
        return Some(class);
    }
    scanned_dlls
        .contains(&dll.to_ascii_lowercase())
        .then_some(Provenance::Title)
}

/// The lower-case DLL names of every image in the scan: a DLL the scan found,
/// which the loader may satisfy through `WithTitleDlls` (it maps only DLLs in
/// `title_dir` that its `wanted` filter accepts and that export the symbol).
/// This is the set an import must be in to count as `title`. Built from the
/// parsed images before anything is classified, so the answer does not depend
/// on the order the walk visited them in.
fn scanned_image_dlls(parsed: &[(PathBuf, ImageInfo)]) -> BTreeSet<String> {
    parsed
        .iter()
        .filter_map(|(path, _)| {
            let name = path.file_name()?.to_string_lossy().to_ascii_lowercase();
            name.ends_with(".dll").then_some(name)
        })
        .collect()
}

pub fn run(paths: Vec<PathBuf>, strict: bool, list_missing: bool) -> Result<()> {
    let paths = crate::default_paths(paths)?;
    let resolver = HleResolver::new(if strict {
        HostPolicy::none()
    } else {
        HostPolicy::default()
    });

    let mut failed = Vec::new();
    let mut parsed: Vec<(PathBuf, ImageInfo)> = Vec::new();

    for root in &paths {
        for entry in walkdir::WalkDir::new(root)
            .into_iter()
            .filter_map(Result::ok)
        {
            let path = entry.path();
            if !entry.file_type().is_file() || !looks_like_pe(path) {
                continue;
            }
            let info = match std::fs::read(path)
                .map_err(anyhow::Error::from)
                .and_then(|d| ImageInfo::parse(&d).map_err(anyhow::Error::from))
            {
                Ok(info) => info,
                Err(e) => {
                    failed.push((path.to_path_buf(), e.to_string()));
                    continue;
                }
            };
            parsed.push((path.to_path_buf(), info));
        }
    }

    let scanned_dlls = scanned_image_dlls(&parsed);

    let mut images = 0usize;
    let mut dlls: BTreeMap<String, DllStats> = BTreeMap::new();
    let mut missing: BTreeMap<(String, String), BTreeSet<PathBuf>> = BTreeMap::new();

    for (path, info) in &parsed {
        images += 1;
        count_image(
            &resolver,
            &scanned_dlls,
            path,
            &mut dlls,
            &mut missing,
            info,
        );
    }

    println!("{images} images scanned, {} unreadable", failed.len());
    for (p, e) in &failed {
        println!("  skipped {}: {e}", p.display());
    }
    println!(
        "\n{:<56} {:>6} {:>6} {:>6} {:>6} {:>8} {:>7}",
        "dll", "funcs", "hle", "host", "title", "missing", "images"
    );
    let (mut f, mut h, mut o, mut t, mut m) = (0, 0, 0, 0, 0);
    for (dll, s) in &dlls {
        println!(
            "{dll:<56} {:>6} {:>6} {:>6} {:>6} {:>8} {:>7}",
            s.functions.len(),
            s.hle,
            s.host,
            s.title,
            s.missing,
            s.images.len()
        );
        f += s.functions.len();
        h += s.hle;
        o += s.host;
        t += s.title;
        m += s.missing;
    }
    println!("{:<56} {f:>6} {h:>6} {o:>6} {t:>6} {m:>8}", "TOTAL");

    if list_missing {
        let mut rows: Vec<_> = missing.into_iter().collect();
        rows.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then_with(|| a.0.cmp(&b.0)));
        println!("\nmissing (by number of images using it)");
        for ((dll, sym), users) in rows {
            println!("  {:>4}  {dll}!{sym}", users.len());
        }
    }
    Ok(())
}

/// Cheap pre-filter: an `MZ` header, regardless of extension (console
/// packages do not always use .exe/.dll).
fn looks_like_pe(path: &Path) -> bool {
    let mut magic = [0u8; 2];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut magic))
        .is_ok()
        && &magic == b"MZ"
}

#[cfg(test)]
mod tests {
    use super::*;
    use larp_pe::ImportSymbol;

    fn name(symbol: &str) -> ImportSymbol {
        ImportSymbol::Name {
            hint: 0,
            name: symbol.to_string(),
        }
    }

    /// An empty image with the given fields set. `larp_pe::ImageInfo` has no
    /// `Default`, so tests spell out the fields they do not care about.
    fn empty_image(imports: Vec<ImportModule>, delay_imports: Vec<ImportModule>) -> ImageInfo {
        ImageInfo {
            machine: 0,
            characteristics: 0,
            timestamp: 0,
            subsystem: 0,
            dll_characteristics: 0,
            image_base: 0,
            size_of_image: 0,
            entry_rva: 0,
            stack_reserve: 0,
            stack_commit: 0,
            sections: Vec::new(),
            imports,
            delay_imports,
            exports: Vec::new(),
            tls: None,
            has_relocations: false,
            has_exception_table: false,
            has_load_config: false,
            codeview: None,
        }
    }

    fn imports(imports: Vec<ImportModule>) -> ImageInfo {
        empty_image(imports, Vec::new())
    }

    fn delay_imports(delay_imports: Vec<ImportModule>) -> ImageInfo {
        empty_image(Vec::new(), delay_imports)
    }

    /// One imported module with the given symbols.
    fn module(dll: &str, symbols: &[&str]) -> ImportModule {
        ImportModule {
            dll: dll.to_string(),
            entries: symbols
                .iter()
                .map(|s| larp_pe::ImportEntry {
                    symbol: name(s),
                    iat_slot_rva: 0,
                })
                .collect(),
        }
    }

    /// Counts one image's imports through the same helper `run` uses.
    fn counts(
        scanned_dlls: &[&str],
        dll: &str,
        symbols: &[&str],
    ) -> (Option<Provenance>, DllStats) {
        count_with(
            scanned_dlls,
            dll,
            symbols,
            imports(vec![module(dll, symbols)]),
        )
    }

    /// Counts one image's delay-load imports through the same helper.
    fn delay_counts(
        scanned_dlls: &[&str],
        dll: &str,
        symbols: &[&str],
    ) -> (Option<Provenance>, DllStats) {
        count_with(
            scanned_dlls,
            dll,
            symbols,
            delay_imports(vec![module(dll, symbols)]),
        )
    }

    fn count_with(
        scanned_dlls: &[&str],
        dll: &str,
        symbols: &[&str],
        info: ImageInfo,
    ) -> (Option<Provenance>, DllStats) {
        let resolver = HleResolver::new(HostPolicy::none());
        let scanned: BTreeSet<String> = scanned_dlls
            .iter()
            .map(|s| s.to_ascii_lowercase())
            .collect();
        let mut dlls: BTreeMap<String, DllStats> = BTreeMap::new();
        let mut missing: BTreeMap<(String, String), BTreeSet<PathBuf>> = BTreeMap::new();
        count_image(
            &resolver,
            &scanned,
            Path::new("title.exe"),
            &mut dlls,
            &mut missing,
            &info,
        );
        let empty = DllStats::default();
        let row = dlls.get(&dll.to_ascii_lowercase()).unwrap_or(&empty);
        let stats = DllStats {
            functions: row.functions.iter().cloned().collect(),
            hle: row.hle,
            host: row.host,
            title: row.title,
            missing: row.missing,
            images: row.images.clone(),
        };
        let provenance = symbols
            .first()
            .map(|s| classify_import(&resolver, dll, &name(s), &scanned))
            .flatten();
        (provenance, stats)
    }

    /// A DLL the scan did not see stays classified by the resolver alone:
    /// the pre-fix counts must not drift. `GetModuleHandleW` is an HLE
    /// export of `kernel32.dll`, so it resolves with no host pass-through.
    #[test]
    fn import_from_unscanned_dll_is_still_hle() {
        let (provenance, stats) = counts(&[], "kernel32.dll", &["GetModuleHandleW"]);
        assert_eq!(provenance, Some(Provenance::Hle));
        assert_eq!(stats.functions.len(), 1);
        assert_eq!(stats.hle, 1);
        assert_eq!(stats.host, 0);
        assert_eq!(stats.title, 0);
        assert_eq!(stats.missing, 0);
    }

    /// A DLL nobody implements and the scan did not see is still a gap.
    #[test]
    fn import_from_unscanned_unknown_dll_is_still_missing() {
        let (provenance, stats) = counts(&[], "somemod.dll", &["SomeEntry"]);
        assert_eq!(provenance, None);
        assert_eq!(stats.functions.len(), 1);
        assert_eq!(stats.hle, 0);
        assert_eq!(stats.host, 0);
        assert_eq!(stats.title, 0);
        assert_eq!(stats.missing, 1);
    }

    /// A delay-load import is an import: it must still be counted, and a
    /// delay-load from a DLL nobody implements must land in `missing`.
    #[test]
    fn delay_import_from_unscanned_unknown_dll_is_missing() {
        let (provenance, stats) = delay_counts(&[], "somemod.dll", &["SomeEntry"]);
        assert_eq!(provenance, None);
        assert_eq!(stats.functions.len(), 1);
        assert_eq!(stats.hle, 0);
        assert_eq!(stats.host, 0);
        assert_eq!(stats.title, 0);
        assert_eq!(stats.missing, 1);
    }

    /// A delay-load import from a DLL the scan saw is `title`, not a gap.
    #[test]
    fn delay_import_from_scanned_title_dll_is_title_not_missing() {
        let (provenance, stats) = delay_counts(&["gamecore.dll"], "GameCore.dll", &["InitGame"]);
        assert_eq!(provenance, Some(Provenance::Title));
        assert_eq!(stats.functions.len(), 1);
        assert_eq!(stats.title, 1);
        assert_eq!(stats.missing, 0);
        assert_eq!(stats.hle, 0);
        assert_eq!(stats.host, 0);
    }

    /// A DLL the scan did see is the title's own: its imports are not gaps.
    #[test]
    fn import_from_scanned_title_dll_is_title_not_missing() {
        let (provenance, stats) = counts(&["gamecore.dll"], "GameCore.dll", &["InitGame"]);
        assert_eq!(provenance, Some(Provenance::Title));
        assert_eq!(stats.functions.len(), 1);
        assert_eq!(stats.title, 1);
        assert_eq!(stats.missing, 0);
        assert_eq!(stats.hle, 0);
        assert_eq!(stats.host, 0);
    }

    /// The set is built the way `run` builds it, from every image the scan
    /// found, so the importing image's `GameCore.dll!InitGame` lands in
    /// `title` even though the image that ships the DLL is counted first.
    #[test]
    fn title_dll_import_is_title_regardless_of_image_order() {
        let mut dlls: BTreeMap<String, DllStats> = BTreeMap::new();
        let mut missing: BTreeMap<(String, String), BTreeSet<PathBuf>> = BTreeMap::new();
        let resolver = HleResolver::new(HostPolicy::none());

        let gamecore = empty_image(Vec::new(), Vec::new());
        let title = imports(vec![module("GameCore.dll", &["InitGame"])]);
        let parsed = vec![
            (PathBuf::from("game\\gamecore.dll"), gamecore),
            (PathBuf::from("game\\title.exe"), title),
        ];
        let scanned = scanned_image_dlls(&parsed);

        for (path, info) in &parsed {
            count_image(
                &resolver,
                &scanned,
                path,
                &mut dlls,
                &mut missing,
                info,
            );
        }

        let stats = dlls.get("gamecore.dll").expect("gamecore.dll row");
        assert_eq!(stats.title, 1);
        assert_eq!(stats.missing, 0);
        assert_eq!(stats.hle, 0);
        assert_eq!(stats.host, 0);
        assert!(missing.is_empty());
    }
}