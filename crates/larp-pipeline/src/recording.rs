//! Shareable shader & pipeline recordings (no copyrighted game code).
//!
//! During gameplay, `larp` records every pipeline the title creates under
//! `<cache_dir>/pipelines/`:
//!
//! - `created-pipelines.bin` (`VICPSOS1`): pipeline recipes — each record holds
//!   its shader stages + 64-bit BLAKE3 container hashes and its D3D12 graphics
//!   state subobjects, with **no shader bytecode**.
//! - `created-shaders.bin` (`VICPSHD1`): the raw console shader containers
//!   (copyrighted game code — never shared).
//! - `quad-pipelines.txt`: pipeline keys that requested a quad-mask pixel shader
//!   variant (hashes only — no shader bytecode).
//!
//! This module packs `created-pipelines.bin` and `quad-pipelines.txt` into a
//! single compressed, checksummed recording file (`LRPSHD01`) that contains
//! zero copyrighted game code and can be freely shared. Another user can apply
//! the shared file against their own game files to populate their local
//! `<cache_dir>/pipelines/` and precompile all shaders and host GPU pipelines
//! before launching the game.

use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

use anyhow::{Context, Result, bail, ensure};

/// Pipeline catalog file name inside `<cache_dir>/pipelines/`.
pub const PIPELINES_FILE: &str = "created-pipelines.bin";
/// Header tag of `created-pipelines.bin` (matches `larp-gpu::pipeline::created`).
pub const PIPELINES_TAG: &[u8; 8] = b"VICPSOS1";

/// Shader container store file name inside `<cache_dir>/pipelines/`.
pub const SHADERS_FILE: &str = "created-shaders.bin";
/// Header tag of `created-shaders.bin` (matches `larp-gpu::pipeline::created`).
pub const SHADERS_TAG: &[u8; 8] = b"VICPSHD1";

/// Quad-mask pipeline key list inside `<cache_dir>/pipelines/`.
pub const QUADS_FILE: &str = "quad-pipelines.txt";

/// Header magic of a shareable recording bundle.
pub const RECORDING_MAGIC: &[u8; 8] = b"LRPSHD01";

/// Header size: 8-byte magic + 32-byte BLAKE3-256 + 8-byte uncompressed length.
const RECORDING_HEADER: usize = 8 + 32 + 8;

/// Upper bound on uncompressed recording payload size (128 MiB).
const MAX_UNCOMPRESSED: usize = 128 << 20;

/// Upper bound on compressed `.hints` file size (32 MiB).
const MAX_COMPRESSED: usize = 32 << 20;

/// Maximum number of pipeline records in a single recording file.
const MAX_PIPELINES: usize = 500_000;

/// Maximum number of quad-mask keys in a single recording file.
const MAX_QUADS: usize = 500_000;

const IO_BUFFER_CAPACITY: usize = 64 * 1024;

/// Shader stage names by their wire index in `created-pipelines.bin`.
pub const STAGE_NAMES: [&str; 8] = [
    "vertex",
    "pixel",
    "domain",
    "hull",
    "geometry",
    "compute",
    "amplification",
    "mesh",
];

/// The 64-bit short container hash used by `larp-gpu` (`blake3::hash(bytes).to_hex()[..16]`).
pub fn short_hash_u64(container: &[u8]) -> u64 {
    let hash = blake3::hash(container);
    let first_eight: [u8; 8] = hash.as_bytes()[..8]
        .try_into()
        .expect("blake3 hash is 32 bytes");
    u64::from_be_bytes(first_eight)
}

/// Formats a 64-bit short container hash as the 16 lowercase hex digits `larp-gpu` uses.
pub fn format_short_hash(hash: u64) -> String {
    format!("{hash:016x}")
}

/// Parses and validates a single `created-pipelines.bin` record body, returning
/// its `(stage_index, shader_hash)` pairs.
pub fn parse_record_shaders(body: &[u8]) -> Option<Vec<(u8, u64)>> {
    let mut at = SliceReader(body);
    let count = usize::from(at.u8()?);
    let mut shaders = Vec::with_capacity(count);
    for _ in 0..count {
        let stage = at.u8()?;
        if usize::from(stage) >= STAGE_NAMES.len() {
            return None;
        }
        let hash = at.u64()?;
        shaders.push((stage, hash));
    }
    let has_state = at.u8()?;
    match has_state {
        0 => {
            if !at.0.is_empty() {
                return None;
            }
        }
        1 => {
            while !at.0.is_empty() {
                let _kind = at.u32()?;
                let len = at.u32()? as usize;
                let _data = at.bytes(len)?;
            }
        }
        _ => return None,
    }
    Some(shaders)
}

/// A shareable, code-free recording of pipeline recipes and quad-mask keys.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Recording {
    /// Optional informational build/title label.
    pub build: String,
    /// Unique pipeline creation record bodies (exact `created-pipelines.bin` body format).
    pub pipelines: Vec<Vec<u8>>,
    /// Unique pipeline keys that needed a quad-mask pixel shader variant.
    pub quads: Vec<String>,
}

/// Summary produced when applying a [`Recording`] to a local `<cache_dir>/pipelines/` folder.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApplyReport {
    /// Total unique shader container hashes referenced by the recording.
    pub shaders_referenced: usize,
    /// Shaders already present in `created-shaders.bin` before applying.
    pub shaders_already_cached: usize,
    /// New shader containers appended to `created-shaders.bin`.
    pub shaders_added: usize,
    /// Referenced shader hashes that could not be found in the supplied containers.
    pub shaders_missing: usize,
    /// Total pipeline records in the recording.
    pub pipelines_total: usize,
    /// Pipeline records whose shaders were all resolved.
    pub pipelines_resolved: usize,
    /// New pipeline records appended to `created-pipelines.bin`.
    pub pipelines_added: usize,
    /// Pipeline records skipped because at least one referenced shader was missing.
    pub pipelines_missing_shader: usize,
    /// New quad-mask keys appended to `quad-pipelines.txt`.
    pub quads_added: usize,
}

impl Recording {
    /// Loads a recording from a local `<cache_dir>/pipelines/` directory
    /// (`created-pipelines.bin` and `quad-pipelines.txt`), deduplicating entries
    /// and ignoring any torn trailing record.
    pub fn from_cache_dir(pipelines_dir: &Path) -> Result<Self> {
        let pipelines_path = pipelines_dir.join(PIPELINES_FILE);
        let raw_pipelines = match std::fs::read(&pipelines_path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => {
                return Err(e).with_context(|| format!("reading {}", pipelines_path.display()));
            }
        };
        let (parsed, _) = parse_pipeline_catalog(&raw_pipelines)
            .with_context(|| format!("parsing {}", pipelines_path.display()))?;

        let mut seen_pipelines: HashSet<[u8; 32]> = HashSet::with_capacity(parsed.len());
        let mut pipelines = Vec::with_capacity(parsed.len());
        for body in parsed {
            if seen_pipelines.insert(*blake3::hash(&body).as_bytes()) {
                pipelines.push(body);
            }
        }

        let quads_path = pipelines_dir.join(QUADS_FILE);
        let raw_quads = match std::fs::read_to_string(&quads_path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
            Err(e) => {
                return Err(e).with_context(|| format!("reading {}", quads_path.display()));
            }
        };
        let mut seen_quads = HashSet::new();
        let mut quads = Vec::new();
        for line in raw_quads.lines().map(str::trim).filter(|l| !l.is_empty()) {
            if seen_quads.insert(line.to_owned()) {
                quads.push(line.to_owned());
            }
        }

        Ok(Self {
            build: String::new(),
            pipelines,
            quads,
        })
    }

    /// Merges another recording into `self`, deduplicating pipeline records and quad keys.
    pub fn merge(&mut self, other: Self) {
        if self.build.is_empty() && !other.build.is_empty() {
            self.build = other.build;
        }
        let mut seen_pipelines: HashSet<[u8; 32]> = self
            .pipelines
            .iter()
            .map(|body| *blake3::hash(body).as_bytes())
            .collect();
        for body in other.pipelines {
            if seen_pipelines.insert(*blake3::hash(&body).as_bytes()) {
                self.pipelines.push(body);
            }
        }
        let mut seen_quads: HashSet<String> = self.quads.iter().cloned().collect();
        for key in other.quads {
            if seen_quads.insert(key.clone()) {
                self.quads.push(key);
            }
        }
    }

    /// All unique 64-bit shader container hashes referenced by this recording's pipelines.
    pub fn referenced_shaders(&self) -> HashSet<u64> {
        let mut hashes = HashSet::new();
        for body in &self.pipelines {
            if let Some(shaders) = parse_record_shaders(body) {
                for (_, hash) in shaders {
                    hashes.insert(hash);
                }
            }
        }
        hashes
    }

    /// Counts unique shader hashes referenced per stage (`STAGE_NAMES` order).
    pub fn unique_shaders_by_stage(&self) -> [usize; 8] {
        let mut by_stage: [HashSet<u64>; 8] = std::array::from_fn(|_| HashSet::new());
        for body in &self.pipelines {
            if let Some(shaders) = parse_record_shaders(body) {
                for (stage, hash) in shaders {
                    if let Some(set) = by_stage.get_mut(usize::from(stage)) {
                        set.insert(hash);
                    }
                }
            }
        }
        by_stage.map(|s| s.len())
    }

    /// Encodes the recording into the compressed, checksummed `LRPSHD01` binary format.
    ///
    /// Streams fields directly through BLAKE3 and zlib into the output buffer
    /// without materializing a contiguous uncompressed copy or `compress_bound`
    /// scratch buffer.
    pub fn encode(&self) -> Result<Vec<u8>> {
        let mut encoder = StreamEncoder::new();
        let build_bytes = self.build.as_bytes();
        let build_len =
            u32::try_from(build_bytes.len()).context("recording build label exceeds u32 length")?;
        encoder.write(&build_len.to_le_bytes())?;
        encoder.write(build_bytes)?;

        let pipe_count =
            u32::try_from(self.pipelines.len()).context("recording pipeline count exceeds u32")?;
        encoder.write(&pipe_count.to_le_bytes())?;
        for body in &self.pipelines {
            ensure!(
                parse_record_shaders(body).is_some(),
                "refusing to encode invalid pipeline record body"
            );
            let len = u32::try_from(body.len()).context("pipeline record exceeds u32 length")?;
            encoder.write(&len.to_le_bytes())?;
            encoder.write(body)?;
        }

        let quad_count =
            u32::try_from(self.quads.len()).context("recording quad count exceeds u32")?;
        encoder.write(&quad_count.to_le_bytes())?;
        for key in &self.quads {
            let bytes = key.as_bytes();
            let len = u32::try_from(bytes.len()).context("quad key exceeds u32 length")?;
            encoder.write(&len.to_le_bytes())?;
            encoder.write(bytes)?;
        }

        encoder.finish()
    }

    /// Decodes and validates a `LRPSHD01` recording file from bytes.
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        ensure!(
            bytes.len() <= MAX_COMPRESSED,
            "compressed recording ({} bytes) exceeds limit ({MAX_COMPRESSED} bytes)",
            bytes.len()
        );
        ensure!(
            bytes.len() >= RECORDING_HEADER,
            "file is too short to be a larp shader recording"
        );
        ensure!(
            &bytes[..8] == RECORDING_MAGIC,
            "unrecognized shader recording header (expected LRPSHD01)"
        );
        let expected_hash: [u8; 32] = bytes[8..40].try_into().expect("32 bytes");
        let raw_len_u64 = u64::from_le_bytes(bytes[40..48].try_into().expect("8 bytes"));
        let raw_len = usize::try_from(raw_len_u64)
            .ok()
            .filter(|&n| n <= MAX_UNCOMPRESSED)
            .with_context(|| format!("recording payload size {raw_len_u64} exceeds limit"))?;

        // Stream zlib directly into the parsed Recording + BLAKE3 hasher in 64 KiB
        // chunks without materializing a contiguous uncompressed copy in memory.
        let mut dec = StreamDecoder::new(&bytes[RECORDING_HEADER..], raw_len);
        let build_len = dec
            .u32()
            .context("truncated recording build label length")? as usize;
        let build_bytes = dec
            .read_vec(build_len)
            .context("truncated recording build label")?;
        let build =
            String::from_utf8(build_bytes).context("recording build label is not valid UTF-8")?;

        let pipe_count = dec.u32().context("truncated recording pipeline count")? as usize;
        ensure!(
            pipe_count <= MAX_PIPELINES,
            "recording pipeline count {pipe_count} exceeds limit"
        );
        let mut pipelines = Vec::with_capacity(pipe_count.min(4096));
        for i in 0..pipe_count {
            let len = dec
                .u32()
                .with_context(|| format!("truncated pipeline record {i} length"))?
                as usize;
            let body = dec
                .read_vec(len)
                .with_context(|| format!("truncated pipeline record {i} body"))?;
            ensure!(
                parse_record_shaders(&body).is_some(),
                "invalid pipeline record {i} in recording"
            );
            pipelines.push(body);
        }

        let quad_count = dec.u32().context("truncated recording quad key count")? as usize;
        ensure!(
            quad_count <= MAX_QUADS,
            "recording quad key count {quad_count} exceeds limit"
        );
        let mut quads = Vec::with_capacity(quad_count.min(1024));
        for i in 0..quad_count {
            let len = dec
                .u32()
                .with_context(|| format!("truncated quad key {i} length"))?
                as usize;
            let key_bytes = dec
                .read_vec(len)
                .with_context(|| format!("truncated quad key {i}"))?;
            let key = String::from_utf8(key_bytes)
                .with_context(|| format!("quad key {i} is not valid UTF-8"))?;
            quads.push(key);
        }

        dec.finish(&expected_hash)?;

        Ok(Self {
            build,
            pipelines,
            quads,
        })
    }

    /// Reads only the 48-byte `LRPSHD01` header from `path` and returns its
    /// 32-byte BLAKE3 payload checksum (fast check without decompressing).
    pub fn read_header_checksum(path: &Path) -> Result<[u8; 32]> {
        let mut file = File::open(path).with_context(|| format!("opening {}", path.display()))?;
        let mut header = [0u8; RECORDING_HEADER];
        file.read_exact(&mut header)
            .with_context(|| format!("reading header of {}", path.display()))?;
        ensure!(
            &header[..8] == RECORDING_MAGIC,
            "not a larp shader recording (missing LRPSHD01 header)"
        );
        let mut checksum = [0u8; 32];
        checksum.copy_from_slice(&header[8..40]);
        Ok(checksum)
    }

    /// Reads and validates a `LRPSHD01` recording file from `path`.
    pub fn read_from(path: &Path) -> Result<Self> {
        let file = File::open(path).with_context(|| format!("opening {}", path.display()))?;
        let meta_len = file
            .metadata()
            .with_context(|| format!("stat {}", path.display()))?
            .len();
        ensure!(
            meta_len <= MAX_COMPRESSED as u64,
            "{} ({meta_len} bytes) exceeds maximum compressed recording size ({MAX_COMPRESSED} bytes)",
            path.display()
        );
        let mut bytes = Vec::with_capacity((meta_len as usize).min(IO_BUFFER_CAPACITY));
        file.take(MAX_COMPRESSED as u64 + 1)
            .read_to_end(&mut bytes)
            .with_context(|| format!("reading {}", path.display()))?;
        ensure!(
            bytes.len() <= MAX_COMPRESSED,
            "{} exceeds maximum compressed recording size ({MAX_COMPRESSED} bytes)",
            path.display()
        );
        Self::decode(&bytes).with_context(|| format!("decoding {}", path.display()))
    }

    /// Writes the encoded recording atomically to `path`, returning bytes written.
    pub fn write_to(&self, path: &Path) -> Result<usize> {
        let encoded = self.encode()?;
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating {}", parent.display()))?;
        }
        let tmp = path.with_extension(format!(
            "{}tmp.{}",
            path.extension()
                .and_then(|e| e.to_str())
                .map(|e| format!("{e}."))
                .unwrap_or_default(),
            std::process::id()
        ));
        let write_result =
            std::fs::write(&tmp, &encoded).and_then(|()| std::fs::rename(&tmp, path));
        if let Err(e) = write_result {
            let _ = std::fs::remove_file(&tmp);
            return Err(e).with_context(|| format!("writing {}", path.display()));
        }
        Ok(encoded.len())
    }
}

/// Indexes all complete shader container hashes already stored in `created-shaders.bin`.
///
/// Returns `(hashes, whole_byte_len)` where `whole_byte_len` is the byte offset
/// after the last complete record (truncating any torn tail record).
pub fn existing_shader_hashes(pipelines_dir: &Path) -> Result<(HashSet<u64>, u64)> {
    let path = pipelines_dir.join(SHADERS_FILE);
    let mut hashes = HashSet::new();
    let file = match File::open(&path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok((hashes, 0)),
        Err(e) => return Err(e).with_context(|| format!("opening {}", path.display())),
    };
    let len = file
        .metadata()
        .with_context(|| format!("stat {}", path.display()))?
        .len();
    if len == 0 {
        return Ok((hashes, 0));
    }
    let mut reader = BufReader::with_capacity(IO_BUFFER_CAPACITY, file);
    let mut tag = [0u8; SHADERS_TAG.len()];
    if !read_complete(&mut reader, &mut tag)? || &tag != SHADERS_TAG {
        bail!(
            "{} has an invalid or unrecognized header (expected VICPSHD1); refusing to overwrite",
            path.display()
        );
    }
    let mut whole = SHADERS_TAG.len() as u64;
    let mut length = [0u8; 4];
    while read_complete(&mut reader, &mut length)? {
        let len = u32::from_le_bytes(length);
        let mut left = len as usize;
        let mut hasher = blake3::Hasher::new();
        while left > 0 {
            let buf = reader.fill_buf()?;
            let count = left.min(buf.len());
            if count == 0 {
                return Ok((hashes, whole));
            }
            hasher.update(&buf[..count]);
            reader.consume(count);
            left -= count;
        }
        let full = hasher.finalize();
        let first_eight: [u8; 8] = full.as_bytes()[..8].try_into().expect("32 bytes");
        hashes.insert(u64::from_be_bytes(first_eight));
        whole += 4 + u64::from(len);
    }
    Ok((hashes, whole))
}

/// Applies `recording` to `pipelines_dir` (`<cache_dir>/pipelines/`), using
/// `containers` (keyed by [`short_hash_u64`]) extracted from the user's own game
/// files.
///
/// Writes `created-shaders.bin` before `created-pipelines.bin` so the catalog
/// never references a shader missing from the shader store. Existing entries are
/// preserved and deduplicated.
pub fn apply_to_cache_dir(
    pipelines_dir: &Path,
    recording: &Recording,
    containers: &HashMap<u64, Vec<u8>>,
) -> Result<ApplyReport> {
    larp_core::ensure_outside_repo(pipelines_dir)?;
    std::fs::create_dir_all(pipelines_dir)
        .with_context(|| format!("creating {}", pipelines_dir.display()))?;

    let (existing_shaders, shaders_whole) = existing_shader_hashes(pipelines_dir)?;
    let referenced = recording.referenced_shaders();

    let mut report = ApplyReport {
        shaders_referenced: referenced.len(),
        pipelines_total: recording.pipelines.len(),
        ..ApplyReport::default()
    };

    // Determine which referenced shaders are available (already cached or newly supplied).
    let mut available: HashSet<u64> = HashSet::with_capacity(referenced.len());
    let mut new_containers: Vec<&[u8]> = Vec::new();
    let mut sorted_referenced: Vec<u64> = referenced.iter().copied().collect();
    sorted_referenced.sort_unstable();
    for hash in sorted_referenced {
        if existing_shaders.contains(&hash) {
            available.insert(hash);
            report.shaders_already_cached += 1;
        } else if let Some(bytes) = containers.get(&hash) {
            available.insert(hash);
            new_containers.push(bytes.as_slice());
            report.shaders_added += 1;
        } else {
            report.shaders_missing += 1;
        }
    }

    // Read and validate existing pipeline and quad catalogs up front before writing
    // anything so a malformed file fails closed without partial writes.
    let pipelines_path = pipelines_dir.join(PIPELINES_FILE);
    let existing_raw = match std::fs::read(&pipelines_path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(e) => {
            return Err(e).with_context(|| format!("reading {}", pipelines_path.display()));
        }
    };
    let (existing_records, pipelines_whole) = parse_pipeline_catalog(&existing_raw)
        .with_context(|| format!("parsing {}", pipelines_path.display()))?;
    let mut existing_set: HashSet<[u8; 32]> = existing_records
        .iter()
        .map(|body| *blake3::hash(body).as_bytes())
        .collect();
    drop(existing_records);

    let quads_path = pipelines_dir.join(QUADS_FILE);
    let existing_quads_text = if recording.quads.is_empty() {
        String::new()
    } else {
        match std::fs::read_to_string(&quads_path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e).with_context(|| format!("reading {}", quads_path.display())),
        }
    };

    // 1. Append newly matched shader containers first.
    if !new_containers.is_empty() {
        append_records(
            &pipelines_dir.join(SHADERS_FILE),
            shaders_whole,
            SHADERS_TAG,
            new_containers.into_iter(),
        )
        .context("appending resolved shaders to created-shaders.bin")?;
    }

    // 2. Append resolved pipeline records not yet present.
    let mut new_pipelines: Vec<&[u8]> = Vec::new();
    for body in &recording.pipelines {
        let Some(shaders) = parse_record_shaders(body) else {
            continue;
        };
        if shaders.iter().all(|(_, h)| available.contains(h)) {
            report.pipelines_resolved += 1;
            if existing_set.insert(*blake3::hash(body).as_bytes()) {
                new_pipelines.push(body.as_slice());
            }
        } else {
            report.pipelines_missing_shader += 1;
        }
    }
    report.pipelines_added = new_pipelines.len();

    if !new_pipelines.is_empty() {
        append_records(
            &pipelines_path,
            pipelines_whole,
            PIPELINES_TAG,
            new_pipelines.into_iter(),
        )
        .context("appending pipelines to created-pipelines.bin")?;
    }

    // 3. Append any new quad-mask pipeline keys.
    if !recording.quads.is_empty() {
        let existing_quads: HashSet<&str> = existing_quads_text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        let new_quads: Vec<&str> = recording
            .quads
            .iter()
            .map(String::as_str)
            .filter(|k| !k.is_empty() && !existing_quads.contains(*k))
            .collect();
        if !new_quads.is_empty() {
            let mut file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&quads_path)
                .with_context(|| format!("opening {}", quads_path.display()))?;
            if !existing_quads_text.is_empty() && !existing_quads_text.ends_with('\n') {
                writeln!(file)?;
            }
            for key in &new_quads {
                writeln!(file, "{key}")?;
            }
            file.sync_data()?;
            report.quads_added = new_quads.len();
        }
    }

    Ok(report)
}

fn parse_pipeline_catalog(bytes: &[u8]) -> Result<(Vec<Vec<u8>>, u64)> {
    if bytes.is_empty() {
        return Ok((Vec::new(), 0));
    }
    ensure!(
        bytes.starts_with(PIPELINES_TAG),
        "invalid or unrecognized pipeline catalog header (expected VICPSOS1)"
    );
    let mut records = Vec::new();
    let mut at = SliceReader(&bytes[PIPELINES_TAG.len()..]);
    let mut whole = PIPELINES_TAG.len();
    while let Some(len) = at.u32() {
        let Some(body) = at.bytes(len as usize) else {
            break;
        };
        if parse_record_shaders(body).is_none() {
            break;
        }
        whole += 4 + body.len();
        records.push(body.to_vec());
    }
    Ok((records, whole as u64))
}

fn append_records<'a>(
    path: &Path,
    mut whole: u64,
    tag: &[u8; 8],
    bodies: impl Iterator<Item = &'a [u8]>,
) -> io::Result<u64> {
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)?;
    file.set_len(whole)?;
    file.seek(SeekFrom::Start(whole))?;
    let mut out = BufWriter::with_capacity(IO_BUFFER_CAPACITY, file);
    if whole == 0 {
        out.write_all(tag)?;
        whole = tag.len() as u64;
    }
    for body in bodies {
        let len = u32::try_from(body.len()).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "catalog record exceeds u32 length",
            )
        })?;
        out.write_all(&len.to_le_bytes())?;
        out.write_all(body)?;
        whole += 4 + u64::from(len);
    }
    out.flush()?;
    let (file, _) = out.into_parts();
    file.sync_data()?;
    Ok(whole)
}

fn read_complete(input: &mut impl Read, bytes: &mut [u8]) -> io::Result<bool> {
    match input.read_exact(bytes) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(e),
    }
}

struct StreamEncoder {
    deflate: zlib_rs::Deflate,
    hasher: blake3::Hasher,
    raw_len: usize,
    out: Vec<u8>,
    chunk: Vec<u8>,
}

impl StreamEncoder {
    fn new() -> Self {
        let mut out = Vec::with_capacity(IO_BUFFER_CAPACITY);
        out.resize(RECORDING_HEADER, 0);
        Self {
            deflate: zlib_rs::Deflate::new(6, true, 15),
            hasher: blake3::Hasher::new(),
            raw_len: 0,
            out,
            chunk: vec![0u8; IO_BUFFER_CAPACITY],
        }
    }

    fn write(&mut self, bytes: &[u8]) -> Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        self.raw_len = self
            .raw_len
            .checked_add(bytes.len())
            .filter(|&n| n <= MAX_UNCOMPRESSED)
            .ok_or_else(|| {
                anyhow::anyhow!("uncompressed recording exceeds limit ({MAX_UNCOMPRESSED} bytes)")
            })?;
        self.hasher.update(bytes);
        self.pump(bytes, zlib_rs::DeflateFlush::NoFlush)
    }

    fn finish(mut self) -> Result<Vec<u8>> {
        self.pump(&[], zlib_rs::DeflateFlush::Finish)?;
        let checksum = self.hasher.finalize();
        self.out[..8].copy_from_slice(RECORDING_MAGIC);
        self.out[8..40].copy_from_slice(checksum.as_bytes());
        self.out[40..48].copy_from_slice(&(self.raw_len as u64).to_le_bytes());
        Ok(self.out)
    }

    fn pump(&mut self, input: &[u8], flush: zlib_rs::DeflateFlush) -> Result<()> {
        let mut in_pos = 0usize;
        loop {
            let prev_in = self.deflate.total_in() as usize;
            let prev_out = self.deflate.total_out() as usize;
            let status = self
                .deflate
                .compress(&input[in_pos..], &mut self.chunk, flush)
                .map_err(|e| anyhow::anyhow!("zlib compression failed: {e:?}"))?;
            let consumed = (self.deflate.total_in() as usize).saturating_sub(prev_in);
            let produced = (self.deflate.total_out() as usize).saturating_sub(prev_out);
            in_pos += consumed;
            if produced > 0 {
                ensure!(
                    self.out.len().saturating_add(produced) <= MAX_COMPRESSED,
                    "compressed recording exceeds limit ({MAX_COMPRESSED} bytes)"
                );
                self.out.extend_from_slice(&self.chunk[..produced]);
            }
            match flush {
                zlib_rs::DeflateFlush::Finish => {
                    if status == zlib_rs::Status::StreamEnd {
                        return Ok(());
                    }
                    ensure!(
                        consumed > 0 || produced > 0,
                        "zlib stream did not finish compressing"
                    );
                }
                _ => {
                    if in_pos >= input.len() && produced < self.chunk.len() {
                        return Ok(());
                    }
                    ensure!(
                        consumed > 0 || produced > 0,
                        "zlib compressor made no progress"
                    );
                }
            }
        }
    }
}

struct StreamDecoder<'a> {
    compressed: &'a [u8],
    in_pos: usize,
    inflate: zlib_rs::Inflate,
    hasher: blake3::Hasher,
    expected_len: usize,
    total_out: usize,
    consumed: usize,
    buf: Vec<u8>,
    buf_pos: usize,
    buf_len: usize,
    eof: bool,
}

impl<'a> StreamDecoder<'a> {
    fn new(compressed: &'a [u8], expected_len: usize) -> Self {
        Self {
            compressed,
            in_pos: 0,
            inflate: zlib_rs::Inflate::new(true, 15),
            hasher: blake3::Hasher::new(),
            expected_len,
            total_out: 0,
            consumed: 0,
            buf: vec![0u8; IO_BUFFER_CAPACITY],
            buf_pos: 0,
            buf_len: 0,
            eof: false,
        }
    }

    fn remaining(&self) -> usize {
        self.expected_len.saturating_sub(self.consumed)
    }

    fn refill(&mut self) -> Result<bool> {
        if self.eof {
            return Ok(false);
        }
        loop {
            let prev_in = self.inflate.total_in() as usize;
            let prev_out = self.inflate.total_out() as usize;
            let status = self
                .inflate
                .decompress(
                    &self.compressed[self.in_pos..],
                    &mut self.buf,
                    zlib_rs::InflateFlush::NoFlush,
                )
                .map_err(|e| anyhow::anyhow!("zlib inflate failed: {e:?}"))?;
            let next_in = self.inflate.total_in() as usize;
            let next_out = self.inflate.total_out() as usize;
            let produced = next_out.saturating_sub(prev_out);
            self.in_pos = next_in;
            self.total_out = self.total_out.saturating_add(produced);
            ensure!(
                self.total_out <= self.expected_len,
                "compressed payload length did not match header"
            );
            if produced > 0 {
                self.hasher.update(&self.buf[..produced]);
                self.buf_pos = 0;
                self.buf_len = produced;
                if status == zlib_rs::Status::StreamEnd {
                    self.eof = true;
                }
                return Ok(true);
            }
            match status {
                zlib_rs::Status::StreamEnd => {
                    self.eof = true;
                    return Ok(false);
                }
                zlib_rs::Status::Ok if next_in != prev_in => continue,
                zlib_rs::Status::Ok | zlib_rs::Status::BufError => {
                    bail!("truncated or corrupt zlib stream in shader recording");
                }
            }
        }
    }

    fn read_exact(&mut self, mut dst: &mut [u8]) -> Result<()> {
        ensure!(
            dst.len() <= self.remaining(),
            "decompressed payload truncated"
        );
        while !dst.is_empty() {
            if self.buf_pos == self.buf_len && !self.refill()? {
                bail!(
                    "decompressed payload truncated ({} of {} bytes)",
                    self.total_out,
                    self.expected_len
                );
            }
            let take = dst.len().min(self.buf_len - self.buf_pos);
            dst[..take].copy_from_slice(&self.buf[self.buf_pos..self.buf_pos + take]);
            self.buf_pos += take;
            self.consumed += take;
            dst = &mut dst[take..];
        }
        Ok(())
    }

    fn u32(&mut self) -> Result<u32> {
        let mut bytes = [0u8; 4];
        self.read_exact(&mut bytes)?;
        Ok(u32::from_le_bytes(bytes))
    }

    fn read_vec(&mut self, len: usize) -> Result<Vec<u8>> {
        ensure!(len <= self.remaining(), "decompressed payload truncated");
        let mut out = vec![0u8; len];
        self.read_exact(&mut out)?;
        Ok(out)
    }

    fn finish(mut self, expected_hash: &[u8; 32]) -> Result<()> {
        ensure!(
            self.buf_pos == self.buf_len,
            "trailing {} unexpected byte(s) in shader recording payload",
            self.buf_len - self.buf_pos
        );
        if !self.eof && self.refill()? {
            bail!(
                "trailing {} unexpected byte(s) in shader recording payload",
                self.buf_len - self.buf_pos
            );
        }
        ensure!(
            self.total_out == self.expected_len,
            "decompressed payload truncated ({} of {} bytes)",
            self.total_out,
            self.expected_len
        );
        ensure!(
            self.in_pos == self.compressed.len(),
            "trailing bytes after compressed shader recording ({} unconsumed)",
            self.compressed.len().saturating_sub(self.in_pos)
        );
        let actual_hash = self.hasher.finalize();
        ensure!(
            actual_hash.as_bytes() == expected_hash,
            "shader recording checksum mismatch (file is corrupted)"
        );
        Ok(())
    }
}

struct SliceReader<'a>(&'a [u8]);

impl<'a> SliceReader<'a> {
    fn bytes(&mut self, len: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(len)?;
        self.0 = rest;
        Some(head)
    }

    fn u8(&mut self) -> Option<u8> {
        self.bytes(1).map(|b| b[0])
    }

    fn u32(&mut self) -> Option<u32> {
        self.bytes(4)
            .and_then(|b| b.try_into().ok())
            .map(u32::from_le_bytes)
    }

    fn u64(&mut self) -> Option<u64> {
        self.bytes(8)
            .and_then(|b| b.try_into().ok())
            .map(u64::from_le_bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_record(shaders: &[(u8, u64)], subobjects: Option<&[(u32, &[u8])]>) -> Vec<u8> {
        let mut body = vec![shaders.len() as u8];
        for &(stage, hash) in shaders {
            body.push(stage);
            body.extend_from_slice(&hash.to_le_bytes());
        }
        match subobjects {
            None => body.push(0),
            Some(subs) => {
                body.push(1);
                for &(kind, data) in subs {
                    body.extend_from_slice(&kind.to_le_bytes());
                    body.extend_from_slice(&(data.len() as u32).to_le_bytes());
                    body.extend_from_slice(data);
                }
            }
        }
        body
    }

    fn temp_dir(label: &str) -> std::path::PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "larp-recording-{label}-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn short_hash_matches_hex_prefix_parsing() {
        let bytes = b"synthetic xbox shader container payload";
        let hex = blake3::hash(bytes).to_hex()[..16].to_owned();
        let parsed = u64::from_str_radix(&hex, 16).unwrap();
        assert_eq!(short_hash_u64(bytes), parsed);
        assert_eq!(format_short_hash(short_hash_u64(bytes)), hex);
    }

    #[test]
    fn recording_encode_decode_round_trip_and_checksum() {
        let vs = b"vertex shader container";
        let ps = b"pixel shader container";
        let cs = b"compute shader container";

        let r1 = synthetic_record(
            &[(0, short_hash_u64(vs)), (1, short_hash_u64(ps))],
            Some(&[(14, &3u32.to_le_bytes())]),
        );
        let r2 = synthetic_record(&[(5, short_hash_u64(cs))], None);

        let rec = Recording {
            build: "test-build-1.0".to_owned(),
            pipelines: vec![r1, r2],
            quads: vec!["0123456789abcdef0123456789abcdef".to_owned()],
        };

        let encoded = rec.encode().unwrap();
        let decoded = Recording::decode(&encoded).unwrap();
        assert_eq!(decoded, rec);
        assert_eq!(decoded.referenced_shaders().len(), 3);
        let by_stage = decoded.unique_shaders_by_stage();
        assert_eq!(by_stage[0], 1); // vertex
        assert_eq!(by_stage[1], 1); // pixel
        assert_eq!(by_stage[5], 1); // compute

        // Flip a byte in the compressed stream -> must fail decode or checksum.
        let mut corrupted = encoded.clone();
        let last = corrupted.len() - 1;
        corrupted[last] ^= 0xff;
        assert!(Recording::decode(&corrupted).is_err());

        // Flip a byte in the magic -> must fail.
        let mut bad_magic = encoded;
        bad_magic[0] = b'X';
        assert!(Recording::decode(&bad_magic).is_err());
    }

    #[test]
    fn merge_deduplicates_pipelines_and_quads() {
        let r1 = synthetic_record(&[(5, 0x1111)], None);
        let r2 = synthetic_record(&[(5, 0x2222)], None);
        let mut a = Recording {
            build: String::new(),
            pipelines: vec![r1.clone()],
            quads: vec!["aaaa".to_owned()],
        };
        let b = Recording {
            build: "1.0.2.1".to_owned(),
            pipelines: vec![r1, r2.clone()],
            quads: vec!["aaaa".to_owned(), "bbbb".to_owned()],
        };
        a.merge(b);
        assert_eq!(a.build, "1.0.2.1");
        assert_eq!(a.pipelines.len(), 2);
        assert_eq!(a.pipelines[1], r2);
        assert_eq!(a.quads, vec!["aaaa", "bbbb"]);
    }

    #[test]
    fn export_and_apply_cache_dir_round_trip() {
        let src_dir = temp_dir("src");
        let dst_dir = temp_dir("dst");

        let vs = b"DXBC_VERTEX_CONTAINER_1".to_vec();
        let ps = b"DXBC_PIXEL_CONTAINER_1".to_vec();
        let cs = b"DXBC_COMPUTE_CONTAINER_1".to_vec();
        let missing_cs = b"DXBC_MISSING_COMPUTE".to_vec();

        let p_gfx = synthetic_record(
            &[(0, short_hash_u64(&vs)), (1, short_hash_u64(&ps))],
            Some(&[(9, &u32::MAX.to_le_bytes())]),
        );
        let p_cs = synthetic_record(&[(5, short_hash_u64(&cs))], None);
        let p_missing = synthetic_record(&[(5, short_hash_u64(&missing_cs))], None);

        // Populate source cache dir (with a torn trailing record to verify resilience).
        append_records(
            &src_dir.join(PIPELINES_FILE),
            0,
            PIPELINES_TAG,
            [p_gfx.as_slice(), p_cs.as_slice(), p_missing.as_slice()].into_iter(),
        )
        .unwrap();
        let mut f = OpenOptions::new()
            .append(true)
            .open(src_dir.join(PIPELINES_FILE))
            .unwrap();
        f.write_all(&999u32.to_le_bytes()).unwrap();
        f.write_all(&[1, 2, 3]).unwrap();
        drop(f);
        std::fs::write(src_dir.join(QUADS_FILE), "deadbeef\ndeadbeef\n").unwrap();

        let exported = Recording::from_cache_dir(&src_dir).unwrap();
        assert_eq!(exported.pipelines.len(), 3);
        assert_eq!(exported.quads, vec!["deadbeef"]);

        let bundle_path = dst_dir.join("shared.hints");
        exported.write_to(&bundle_path).unwrap();
        let loaded = Recording::read_from(&bundle_path).unwrap();
        assert_eq!(loaded, exported);

        // Apply to destination cache with 3 of the 4 shaders available.
        let mut containers = HashMap::new();
        containers.insert(short_hash_u64(&vs), vs.clone());
        containers.insert(short_hash_u64(&ps), ps.clone());
        containers.insert(short_hash_u64(&cs), cs.clone());

        let cache_dst = dst_dir.join("pipelines");
        let report = apply_to_cache_dir(&cache_dst, &loaded, &containers).unwrap();
        assert_eq!(report.shaders_referenced, 4);
        assert_eq!(report.shaders_already_cached, 0);
        assert_eq!(report.shaders_added, 3);
        assert_eq!(report.shaders_missing, 1);
        assert_eq!(report.pipelines_total, 3);
        assert_eq!(report.pipelines_resolved, 2);
        assert_eq!(report.pipelines_added, 2);
        assert_eq!(report.pipelines_missing_shader, 1);
        assert_eq!(report.quads_added, 1);

        // Re-applying is idempotent.
        let report2 = apply_to_cache_dir(&cache_dst, &loaded, &containers).unwrap();
        assert_eq!(report2.shaders_already_cached, 3);
        assert_eq!(report2.shaders_added, 0);
        assert_eq!(report2.pipelines_added, 0);
        assert_eq!(report2.quads_added, 0);

        // Destination cache reads back cleanly.
        let re_exported = Recording::from_cache_dir(&cache_dst).unwrap();
        assert_eq!(re_exported.pipelines, vec![p_gfx, p_cs]);
        assert_eq!(re_exported.quads, vec!["deadbeef"]);

        let _ = std::fs::remove_dir_all(src_dir);
        let _ = std::fs::remove_dir_all(dst_dir);
    }

    #[test]
    fn import_keeps_quad_keys_separate_and_repeatable() {
        let key = "b".repeat(32);
        let rec = Recording {
            quads: vec![key.clone()],
            ..Default::default()
        };
        let a = "a".repeat(32);
        for tail in [
            None,
            Some(String::new()),
            Some("123".into()),
            Some(a.clone()),
            Some(format!("{a}\n")),
            Some(format!("{a}\r\n")),
        ] {
            let dir = temp_dir("quad-tail");
            let path = dir.join(QUADS_FILE);
            let old = tail.as_deref().unwrap_or_default();
            if tail.is_some() {
                std::fs::write(&path, old).unwrap();
            }
            let sep = if old.is_empty() || old.ends_with('\n') {
                ""
            } else {
                "\n"
            };
            let expected = format!("{old}{sep}{key}\n");
            for added in [1, 0] {
                let report = apply_to_cache_dir(&dir, &rec, &HashMap::new()).unwrap();
                assert_eq!(report.quads_added, added);
                assert_eq!(std::fs::read_to_string(&path).unwrap(), expected);
            }
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn import_preserves_an_unreadable_quad_catalog() {
        let dir = temp_dir("quad-invalid");
        let path = dir.join(QUADS_FILE);
        std::fs::write(&path, [0xff]).unwrap();
        let shader = b"DXBC-quad-invalid-test".to_vec();
        let hash = short_hash_u64(&shader);
        let rec = Recording {
            pipelines: vec![synthetic_record(&[(5, hash)], None)],
            quads: vec!["b".repeat(32)],
            ..Default::default()
        };
        let mut containers = HashMap::new();
        containers.insert(hash, shader);

        assert!(apply_to_cache_dir(&dir, &rec, &containers).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), [0xff]);
        assert!(!dir.join(SHADERS_FILE).exists());
        assert!(!dir.join(PIPELINES_FILE).exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn decode_rejects_forged_large_length_without_preallocating() {
        let mut forged = Vec::with_capacity(RECORDING_HEADER + 4);
        forged.extend_from_slice(RECORDING_MAGIC);
        forged.extend_from_slice(&[0u8; 32]);
        forged.extend_from_slice(&(MAX_UNCOMPRESSED as u64).to_le_bytes());
        forged.extend_from_slice(&[0x78, 0x9c, 0xff, 0xff]);
        assert!(Recording::decode(&forged).is_err());
    }

    #[test]
    fn read_from_rejects_oversized_file_before_reading() {
        let dir = temp_dir("oversized-file");
        let path = dir.join("too-big.hints");
        let file = File::create(&path).unwrap();
        file.set_len(MAX_COMPRESSED as u64 + 1).unwrap();
        drop(file);

        assert!(Recording::read_from(&path).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn decode_rejects_trailing_bytes_after_zlib_stream() {
        let rec = Recording {
            build: "1.0.2.1".to_owned(),
            pipelines: vec![synthetic_record(&[(5, 0x1234)], None)],
            quads: Vec::new(),
        };
        let mut encoded = rec.encode().unwrap();
        encoded.extend_from_slice(b"trailing-garbage");
        assert!(Recording::decode(&encoded).is_err());
    }

    #[test]
    fn import_preserves_malformed_shader_store() {
        let shader = b"DXBC-malformed-shader-test".to_vec();
        let hash = short_hash_u64(&shader);
        let rec = Recording {
            pipelines: vec![synthetic_record(&[(5, hash)], None)],
            ..Default::default()
        };
        let mut containers = HashMap::new();
        containers.insert(hash, shader);

        for bad in [&b"VIC"[..], &b"BADTAG00existing-shader-bytes"[..]] {
            let dir = temp_dir("malformed-shaders");
            let shaders_path = dir.join(SHADERS_FILE);
            std::fs::write(&shaders_path, bad).unwrap();

            assert!(apply_to_cache_dir(&dir, &rec, &containers).is_err());
            assert_eq!(std::fs::read(&shaders_path).unwrap(), bad);
            assert!(!dir.join(PIPELINES_FILE).exists());
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn import_preserves_malformed_pipeline_catalog() {
        let shader = b"DXBC-malformed-pipeline-test".to_vec();
        let hash = short_hash_u64(&shader);
        let rec = Recording {
            pipelines: vec![synthetic_record(&[(5, hash)], None)],
            ..Default::default()
        };
        let mut containers = HashMap::new();
        containers.insert(hash, shader);

        for bad in [&b"VIC"[..], &b"BADTAG00existing-pipeline-bytes"[..]] {
            let dir = temp_dir("malformed-pipelines");
            let pipelines_path = dir.join(PIPELINES_FILE);
            std::fs::write(&pipelines_path, bad).unwrap();

            assert!(apply_to_cache_dir(&dir, &rec, &containers).is_err());
            assert_eq!(std::fs::read(&pipelines_path).unwrap(), bad);
            assert!(!dir.join(SHADERS_FILE).exists());
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}
