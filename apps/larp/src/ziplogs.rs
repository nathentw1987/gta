//! `larp zip-logs`: bundles the latest logs and settings into a single `.zip`
//! with the user's own profile path and common profile paths redacted in
//! text entries.

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};

// Wine's Windows user can differ from the host account. Match the profile
// directory itself, including mixed separators and escaped log paths.
fn sanitize_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut copied = 0;
    let sep = ['/', '\\'];
    for (i, _) in input.match_indices(sep) {
        if i < copied {
            continue;
        }
        // Only absolute paths. Leave ordinary asset folders like data/users/ intact.
        if input[..i]
            .ends_with(|c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | '\\'))
        {
            continue;
        }
        if input[i..].starts_with("//")
            && (input[..i].ends_with("http:") || input[..i].ends_with("https:"))
        {
            continue;
        }
        let path = input[i..].trim_start_matches(sep);
        let Some(end) = path.find(sep) else { continue };
        let root = &path[..end];
        if !root.eq_ignore_ascii_case("Users") && !root.eq_ignore_ascii_case("home") {
            continue;
        }
        let rest = path[end..].trim_start_matches(sep);
        let user = rest
            .split(['/', '\\', '"', '\r', '\n', '\t', '\0'])
            .next()
            .unwrap_or_default();
        // Preserve a trailing diagnostic. A space alone can be part of the name.
        let user = user.split_once(": ").map_or(user, |(name, _)| name);
        if user.is_empty() || matches!(user, "." | ".." | "<user>") {
            continue;
        }
        let start = input.len() - rest.len();
        out.push_str(&input[copied..start]);
        out.push_str("<user>");
        copied = start + user.len();
    }
    out.push_str(&input[copied..]);
    out
}

#[cfg(test)]
mod redaction_tests {
    use super::sanitize_text;

    #[test]
    fn masks_profile_components_without_relying_on_the_process_username() {
        for (input, expected) in [
            (r"D:\uSeRs\Example Name\logs", r"D:\uSeRs\<user>\logs"),
            (r"C:/Users/Tést-user\cache", r"C:/Users/<user>\cache"),
            (r"Z:\home\host-user\game", r"Z:\home\<user>\game"),
            (
                r#"{"path":"C:\\Users\\Example\\file"}"#,
                r#"{"path":"C:\\Users\\<user>\\file"}"#,
            ),
            (
                "a=/home/x/a b=/home/y/b",
                "a=/home/<user>/a b=/home/<user>/b",
            ),
            ("\"/home/Example Name\"\r\nnext", "\"/home/<user>\"\r\nnext"),
        ] {
            assert_eq!(sanitize_text(input), expected);
            assert_eq!(sanitize_text(expected), expected);
        }
    }

    #[test]
    fn preserves_unrelated_diagnostics() {
        assert_eq!(
            sanitize_text(r"C:\Users\Example Name: access denied"),
            r"C:\Users\<user>: access denied"
        );
        assert_eq!(
            sanitize_text("https://users/example/log"),
            "https://users/example/log"
        );
        let input = r"data/users/mesh /home/../lib D:\UsersBackup\file C:\Users\";
        assert_eq!(sanitize_text(input), input);
    }
}

/// The components of a profile folder's path (`D:\Profiles\Alice` gives
/// `D:`, `Profiles`, `Alice`), for [`redact_profile`]; `None` for a path
/// with no folder above its last component, where there is nothing to tell
/// the profile's name from any other word.
fn profile_components(profile: &str) -> Option<Vec<&str>> {
    let parts: Vec<&str> = profile
        .split(['/', '\\'])
        .filter(|part| !part.is_empty())
        .collect();
    (parts.len() >= 2).then_some(parts)
}

/// Where `component` ends in `text` if `text` starts with it, compared
/// without regard to case.
fn component_end(text: &str, component: &str) -> Option<usize> {
    let mut rest = text.char_indices();
    let mut end = 0;
    for wanted in component.chars() {
        let (at, found) = rest.next()?;
        if !found.to_lowercase().eq(wanted.to_lowercase()) {
            return None;
        }
        end = at + found.len_utf8();
    }
    Some(end)
}

/// Whether a path component can end where `rest` begins: at the end of the
/// text, at a separator, or at a character that closes a path in a log
/// line. A letter, a digit or another character of a name means a longer
/// name that only starts alike (`Alice2`, `Alice.bak`), which is not the
/// profile's.
fn ends_component(rest: &str) -> bool {
    let mut chars = rest.chars();
    match chars.next() {
        None => true,
        Some('.') => chars.next().is_none_or(char::is_whitespace),
        Some(c) => {
            c.is_whitespace()
                || matches!(
                    c,
                    '/' | '\\' | '"' | '\'' | '\0' | ':' | ',' | ';' | ')' | ']' | '}' | '<' | '>' | '|' | '?' | '*'
                )
        }
    }
}

/// `input` with the last component of the user's own profile folder
/// replaced by `<user>` wherever the folder's whole path is written:
/// in any case, with either separator, and with separators doubled as an
/// escaped path has them. [`sanitize_text`] knows a profile by the folder
/// above it (`Users`, `home`); this one knows the folder Windows gives
/// (`USERPROFILE`), which can be anywhere (`D:\Profiles\Alice`) and need not
/// be named as the account is.
fn redact_profile(input: &str, profile: &str) -> String {
    let Some(parts) = profile_components(profile) else {
        return input.to_owned();
    };
    let sep = ['/', '\\'];
    let mut out = String::with_capacity(input.len());
    let mut copied = 0;
    for (start, _) in input.char_indices() {
        if start < copied {
            continue;
        }
        // Not in the middle of a longer word (`XD:\Profiles\Alice`).
        if input[..start].ends_with(char::is_alphanumeric) {
            continue;
        }
        let mut at = start;
        let mut name = start;
        let mut matched = true;
        for (i, part) in parts.iter().enumerate() {
            if i > 0 {
                let after = input[at..].trim_start_matches(sep);
                if after.len() == input.len() - at {
                    matched = false;
                    break;
                }
                at = input.len() - after.len();
            }
            name = at;
            match component_end(&input[at..], part) {
                Some(len) => at += len,
                None => {
                    matched = false;
                    break;
                }
            }
        }
        if matched && ends_component(&input[at..]) {
            out.push_str(&input[copied..name]);
            out.push_str("<user>");
            copied = at;
        }
    }
    out.push_str(&input[copied..]);
    out
}

/// The user's profile folder as Windows gives it (`USERPROFILE`), read once.
fn own_profile() -> Option<&'static str> {
    static PROFILE: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    PROFILE
        .get_or_init(|| std::env::var("USERPROFILE").ok().filter(|p| !p.trim().is_empty()))
        .as_deref()
}

/// Every redaction of a text entry: the user's own profile folder by its
/// exact path ([`redact_profile`]), then profile folders by where they
/// lie ([`sanitize_text`]).
fn redact(input: &str, profile: Option<&str>) -> String {
    match profile {
        Some(profile) => sanitize_text(&redact_profile(input, profile)),
        None => sanitize_text(input),
    }
}

#[cfg(test)]
mod profile_redaction_tests {
    use super::{redact, redact_profile};

    #[test]
    fn a_profile_outside_users_is_redacted_by_its_exact_path() {
        // No `Users` or `home` above it, and not named as the account is:
        // only the path Windows gives finds it.
        let profile = r"D:\Profiles\Alice";
        for (input, expected) in [
            (r"cache D:\Profiles\Alice\AppData\Local\larp", r"cache D:\Profiles\<user>\AppData\Local\larp"),
            (r"d:/profiles/ALICE/x", r"d:/profiles/<user>/x"),
            (r#"{"path":"D:\\Profiles\\Alice\\file"}"#, r#"{"path":"D:\\Profiles\\<user>\\file"}"#),
            ("folder=D:\\Profiles\\Alice\r\nnext", "folder=D:\\Profiles\\<user>\r\nnext"),
            (r"D:\Profiles\Alice: access denied", r"D:\Profiles\<user>: access denied"),
            (r"D:\Profiles\Alice", r"D:\Profiles\<user>"),
            (r"a D:\Profiles\Alice\x b D:/Profiles/Alice/y", r"a D:\Profiles\<user>\x b D:/Profiles/<user>/y"),
            (r"left D:\Profiles\Alice.", r"left D:\Profiles\<user>."),
        ] {
            assert_eq!(redact_profile(input, profile), expected);
            // What is redacted stays as it is.
            assert_eq!(redact_profile(expected, profile), expected);
            assert_eq!(redact(input, Some(profile)), expected);
        }
    }

    #[test]
    fn a_longer_name_that_starts_alike_is_left_alone() {
        let profile = r"D:\Profiles\Alice";
        for input in [
            r"D:\Profiles\Alice2\file",
            r"D:\Profiles\Alice.bak\file",
            r"D:\Profiles\Alice_old",
            r"D:\Profiles\Alicia\file",
            r"XD:\Profiles\Alice\file",
            r"D:\Profiles2\Alice\file",
            r"D:\Profiles",
            r"Alice opened D:\Profiles",
            "",
        ] {
            assert_eq!(redact_profile(input, profile), input, "{input}");
        }
    }

    #[test]
    fn short_and_unicode_names_and_other_drives_are_redacted() {
        assert_eq!(redact_profile(r"E:\P\A\log", r"E:\P\A"), r"E:\P\<user>\log");
        assert_eq!(redact_profile(r"E:\P\AB\log", r"E:\P\A"), r"E:\P\AB\log");
        assert_eq!(
            redact_profile(r"x:\хранилище\ЖЕНЯ\play.log", r"X:\Хранилище\Женя"),
            r"x:\хранилище\<user>\play.log"
        );
        assert_eq!(
            redact_profile(r"\\server\share\Tést-user\cache", r"\\server\share\Tést-user"),
            r"\\server\share\<user>\cache"
        );
    }

    #[test]
    fn a_profile_with_no_folder_above_it_redacts_nothing() {
        for profile in ["", "Alice", r"D:\", "/"] {
            assert_eq!(redact_profile(r"D:\ Alice D:\Alice", profile), r"D:\ Alice D:\Alice");
        }
    }

    #[test]
    fn the_exact_path_and_the_common_folders_are_both_redacted() {
        // The account's name differs from its folder's, and a second
        // profile is named on the same line.
        let line = r"C:\Users\Bob\x and D:\Profiles\Alice\y";
        assert_eq!(
            redact(line, Some(r"D:\Profiles\Alice")),
            r"C:\Users\<user>\x and D:\Profiles\<user>\y"
        );
        // Without a profile folder to go by, the common folders still are.
        assert_eq!(redact(line, None), r"C:\Users\<user>\x and D:\Profiles\Alice\y");
        // A profile under `Users` is redacted once, not twice.
        assert_eq!(
            redact(r"C:\Users\Alice\x", Some(r"C:\Users\Alice")),
            r"C:\Users\<user>\x"
        );
    }
}

/// CRC-32 (IEEE 802.3, reflected `0xEDB8_8320`) table, built at compile time:
/// no dependency and nothing built per archive.
const CRC32_TABLE: [u32; 256] = crc32_table();

const fn crc32_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut crc = i as u32;
        let mut bit = 0;
        while bit < 8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
            bit += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc = (crc >> 8) ^ CRC32_TABLE[((crc ^ u32::from(byte)) & 0xFF) as usize];
    }
    !crc
}

/// Writes a standard uncompressed (Store) ZIP file containing `(name, bytes)` entries.
/// The text of a log or settings file whatever its encoding: UTF-16 by its
/// byte order mark (LE or BE), UTF-8 without its mark, and anything else as
/// UTF-8 with the bytes that are not UTF-8 replaced, so no file is left out of
/// the zip for its encoding. A UTF-16 file cut off after an odd byte ends
/// in U+FFFD for it.
fn decode_text(bytes: &[u8]) -> String {
    let utf16 = |rest: &[u8], word: fn([u8; 2]) -> u16| {
        let words = rest.chunks_exact(2).map(|c| word([c[0], c[1]]));
        let mut text: String = char::decode_utf16(words)
            .map(|c| c.unwrap_or('\u{FFFD}'))
            .collect();
        if !rest.len().is_multiple_of(2) {
            text.push('\u{FFFD}');
        }
        text
    };
    match bytes {
        [0xFF, 0xFE, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => utf16(rest, u16::from_be_bytes),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// Adds the file at `path`, decoded ([`decode_text`]) and redacted
/// ([`redact`]), to `entries` as `zip_name`; a file that cannot be
/// read is left out.
fn add_text_file(entries: &mut Vec<(String, Vec<u8>)>, zip_name: String, path: &Path) {
    if let Ok(bytes) = fs::read(path) {
        let clean = redact(&decode_text(&bytes), own_profile());
        entries.push((zip_name, clean.into_bytes()));
    }
}

/// How much of a priority log (`play.log`/`crashes.log`) one archive reads.
///
/// Twice [`MAX_LOG_BYTES`]: the main and crash logs are the most useful part
/// of a bug report, so they get the whole auxiliary budget twice over, while
/// a runaway log still cannot exhaust memory. A larger file is bundled as its
/// last `PRIORITY_MAX_BYTES` bytes (the end of a log holds the crash), with a
/// marker line saying so.
const PRIORITY_MAX_BYTES: u64 = 32 * 1024 * 1024;

/// The line prepended to a truncated priority log, with the exact limit.
fn truncated_marker() -> String {
    format!(
        "[zip-logs: truncated to the last {} MiB of this log]\n",
        PRIORITY_MAX_BYTES / (1024 * 1024)
    )
}

/// The encodings a log can start with, as [`read_log_tail`] must repair a
/// tail cut out of the middle of the file for [`decode_text`].
#[derive(Clone, Copy, PartialEq, Eq)]
enum TextEncoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
}

impl TextEncoding {
    /// The encoding a file starts with, from its first up to three bytes.
    fn of(head: &[u8]) -> Self {
        match head {
            [0xFF, 0xFE, ..] => Self::Utf16Le,
            [0xFE, 0xFF, ..] => Self::Utf16Be,
            [0xEF, 0xBB, 0xBF, ..] => Self::Utf8Bom,
            _ => Self::Utf8,
        }
    }

    /// The byte order mark [`decode_text`] recognises this encoding by.
    fn bom(self) -> &'static [u8] {
        match self {
            Self::Utf16Le => &[0xFF, 0xFE],
            Self::Utf16Be => &[0xFE, 0xFF],
            Self::Utf8Bom => &[0xEF, 0xBB, 0xBF],
            Self::Utf8 => &[],
        }
    }

    fn is_utf16(self) -> bool {
        matches!(self, Self::Utf16Le | Self::Utf16Be)
    }
}

/// The last `max_bytes` of the log at `path` prepared for [`decode_text`],
/// and whether it was cut: reads the whole file when it fits, otherwise
/// seeks first. A cut UTF-16 log keeps its byte order mark, on a code-unit
/// boundary, so its tail does not decode to NUL-interleaved text; a cut
/// UTF-8 log starts after its first line break, dropping a partial line.
fn read_log_tail(path: &Path, max_bytes: u64) -> io::Result<(Vec<u8>, bool)> {
    let mut file = fs::File::open(path)?;
    let len = file.metadata()?.len();
    if len <= max_bytes {
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        return Ok((bytes, false));
    }
    let mut head = Vec::with_capacity(3);
    (&mut file).take(3).read_to_end(&mut head)?;
    let encoding = TextEncoding::of(&head);
    let mut offset = len - max_bytes;
    if encoding.is_utf16() {
        // A UTF-16 code unit is two bytes: start the tail on one so the byte
        // order mark prepended below decodes it. At most one byte is lost.
        offset += offset % 2;
    }
    file.seek(SeekFrom::Start(offset))?;
    let mut tail = Vec::new();
    (&mut file).take(len - offset).read_to_end(&mut tail)?;
    if encoding.is_utf16() {
        let mut with_bom = encoding.bom().to_vec();
        with_bom.extend_from_slice(&tail);
        return Ok((with_bom, true));
    }
    // Drop the first, partial line. A tail that is one long line has no line
    // after that break to keep: keep it whole rather than bundle nothing.
    if let Some(break_at) = tail.iter().position(|&byte| byte == b'\n') {
        if break_at + 1 < tail.len() {
            tail.drain(..=break_at);
        }
    }
    Ok((tail, true))
}

/// Adds a priority log to `entries`, decoded and redacted like any text
/// entry but read tail-bounded ([`read_log_tail`], `max_bytes`): a truncated
/// one is marked first. A file that cannot be read is left out. The limit is
/// a parameter so tests can cut a small log.
fn add_priority_log_with(
    entries: &mut Vec<(String, Vec<u8>)>,
    zip_name: String,
    path: &Path,
    max_bytes: u64,
) {
    if let Ok((bytes, truncated)) = read_log_tail(path, max_bytes) {
        let mut clean = redact(&decode_text(&bytes), own_profile());
        if truncated {
            clean.insert_str(0, &truncated_marker());
        }
        entries.push((zip_name, clean.into_bytes()));
    }
}

/// [`add_priority_log_with`] at the real priority limit.
fn add_priority_log(entries: &mut Vec<(String, Vec<u8>)>, zip_name: String, path: &Path) {
    add_priority_log_with(entries, zip_name, path, PRIORITY_MAX_BYTES);
}

/// Chooses a fresh archive name without replacing an earlier diagnostic bundle.
fn next_zip_path(out_dir: &Path, stamp: u64) -> PathBuf {
    let first = out_dir.join(format!("larp-logs-{stamp}.zip"));
    if !first.exists() {
        return first;
    }
    for suffix in 1u64.. {
        let candidate = out_dir.join(format!("larp-logs-{stamp}-{suffix}.zip"));
        if !candidate.exists() {
            return candidate;
        }
    }
    unreachable!("the finite directory cannot contain every u64 suffix")
}

/// Rejects entries whose size, or the running archive offset they push past
/// `u32::MAX`, cannot be represented in a 32-bit zip, instead of silently
/// truncating them in the headers. Pure: takes `(name, len)` pairs, no data.
fn validate_zip_sizes(entries: &[(&str, usize)]) -> Result<()> {
    // The EOCD entry counts are 16-bit fields.
    if entries.len() > usize::from(u16::MAX) {
        anyhow::bail!(
            "zip has {} entries, more than the u16::MAX ({}) a classic zip can hold",
            entries.len(),
            u16::MAX
        );
    }
    let mut offset: u64 = 0;
    // Central directory bytes: 46-byte header + name, per entry. The EOCD
    // central-directory size is a 32-bit field.
    let mut central: u64 = 0;
    for (name, len) in entries {
        let len = u64::try_from(*len).unwrap_or(u64::MAX);
        let name_len = u64::try_from(name.len()).unwrap_or(u64::MAX);
        // The local and central headers write the name length as u16.
        if name_len > u64::from(u16::MAX) {
            anyhow::bail!(
                "zip entry {name:?} has a name of {name_len} bytes, longer than u16::MAX ({})",
                u16::MAX
            );
        }
        // Local header (30 bytes) + name + data, the bytes this entry adds.
        // Saturating: a fabricated len near usize::MAX must not overflow here.
        let entry = 30u64.saturating_add(name_len).saturating_add(len);
        offset = offset.saturating_add(entry);
        central = central.saturating_add(46u64.saturating_add(name_len));
        if len > u32::MAX as u64 || offset > u32::MAX as u64 {
            anyhow::bail!(
                "zip entry {name:?} does not fit in a 32-bit zip (size {len} bytes, running offset {offset})"
            );
        }
    }
    // The EOCD central-directory size is a 32-bit field.
    if central > u32::MAX as u64 {
        anyhow::bail!(
            "zip central directory would be {central} bytes, larger than u32::MAX ({})",
            u32::MAX
        );
    }
    Ok(())
}

fn write_zip(dest: &Path, entries: &[(String, Vec<u8>)]) -> Result<()> {
    let sizes: Vec<(&str, usize)> = entries.iter().map(|(n, d)| (n.as_str(), d.len())).collect();
    validate_zip_sizes(&sizes)?;
    // create_new closes the race between choosing a free name and creating it.
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dest)
        .with_context(|| format!("creating {}", dest.display()))?;
    let mut central = Vec::new();
    let mut offset = 0u32;

    for (name, data) in entries {
        let name_bytes = name.as_bytes();
        let crc = crc32(data);
        // Checked above by validate_zip_sizes: both fit in u32.
        let size = u32::try_from(data.len()).expect("entry size validated before writing");

        // Local file header
        let mut local = Vec::with_capacity(30 + name_bytes.len());
        local.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
        local.extend_from_slice(&20u16.to_le_bytes()); // version needed
        const UTF8_NAMES: u16 = 1 << 11;
        local.extend_from_slice(&UTF8_NAMES.to_le_bytes());
        local.extend_from_slice(&0u16.to_le_bytes()); // method = Store
        local.extend_from_slice(&0u16.to_le_bytes()); // mod time
        local.extend_from_slice(&0u16.to_le_bytes()); // mod date
        local.extend_from_slice(&crc.to_le_bytes());
        local.extend_from_slice(&size.to_le_bytes());
        local.extend_from_slice(&size.to_le_bytes());
        local.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        local.extend_from_slice(&0u16.to_le_bytes()); // extra len
        local.extend_from_slice(name_bytes);

        f.write_all(&local)?;
        f.write_all(data)?;

        // Central directory header
        central.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes()); // version made by
        central.extend_from_slice(&20u16.to_le_bytes()); // version needed
        central.extend_from_slice(&UTF8_NAMES.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // method = Store
        central.extend_from_slice(&0u16.to_le_bytes()); // mod time
        central.extend_from_slice(&0u16.to_le_bytes()); // mod date
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // extra len
        central.extend_from_slice(&0u16.to_le_bytes()); // comment len
        central.extend_from_slice(&0u16.to_le_bytes()); // disk start
        central.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        central.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name_bytes);

        // Checked above: the running offset cannot exceed u32::MAX.
        offset += u32::try_from(local.len() + data.len()).expect("entry size validated before writing");
    }

    let cd_offset = offset;
    // Checked above by validate_zip_sizes: fits in u32.
    let cd_size = u32::try_from(central.len()).expect("central directory size validated before writing");
    f.write_all(&central)?;

    // End of central directory record
    // Checked above by validate_zip_sizes: fits in u16.
    let count = u16::try_from(entries.len()).expect("entry count validated before writing");
    f.write_all(&0x0605_4B50u32.to_le_bytes())?;
    f.write_all(&0u16.to_le_bytes())?;
    f.write_all(&0u16.to_le_bytes())?;
    f.write_all(&count.to_le_bytes())?;
    f.write_all(&count.to_le_bytes())?;
    f.write_all(&cd_size.to_le_bytes())?;
    f.write_all(&cd_offset.to_le_bytes())?;
    f.write_all(&0u16.to_le_bytes())?;
    Ok(())
}

/// Writes an archive without losing a name if another collector wins the race.
fn write_zip_unique(out_dir: &Path, stamp: u64, entries: &[(String, Vec<u8>)]) -> Result<PathBuf> {
    write_zip_unique_with(out_dir, stamp, entries, write_zip)
}

fn write_zip_unique_with(
    out_dir: &Path,
    stamp: u64,
    entries: &[(String, Vec<u8>)],
    mut write: impl FnMut(&Path, &[(String, Vec<u8>)]) -> Result<()>,
) -> Result<PathBuf> {
    loop {
        let dest = next_zip_path(out_dir, stamp);
        match write(&dest, entries) {
            Ok(()) => return Ok(dest),
            Err(error)
                if error.chain().any(|cause| {
                    cause
                        .downcast_ref::<io::Error>()
                        .is_some_and(|io_error| io_error.kind() == io::ErrorKind::AlreadyExists)
                }) =>
            {
                // Another process created this candidate after next_zip_path checked it.
            }
            Err(error) => return Err(error),
        }
    }
}
/// The controls file larp reads, the first of its places that is a file,
/// in the order `gameinput::mouse` tries them: `LARP_CONTROLS_INI`
/// (`explicit`, trimmed), `<root>\controls.ini`,
/// `<root>\data\7952987A\controls.ini`, `<bin>\controls.ini`, then the working folder's (`cwd`).
fn controls_file(
    explicit: Option<&str>,
    root: &Path,
    bin_dir: &Path,
    cwd: Option<&Path>,
) -> Option<PathBuf> {
    let explicit = explicit.map(str::trim).filter(|p| !p.is_empty()).map(PathBuf::from);
    explicit
        .into_iter()
        .chain([
            root.join("controls.ini"),
            root.join("data").join("7952987A").join("controls.ini"),
            bin_dir.join("controls.ini"),
        ])
        .chain(cwd.map(|d| d.join("controls.ini")))
        .find(|p| p.is_file())
}

/// The data folders to take each title's `crashes.log` and `settings.ini`
/// from, with the folder name they get in the zip: the one larp uses
/// (`configured`, `larp_core::Config`'s: `LARP_DATA_DIR`, else the user's
/// folder) as `data`, and without the variable (`env_set`) the folder beside
/// larp as well, which the launchers point the variable at.
fn data_dirs(configured: Option<PathBuf>, env_set: bool, root: &Path) -> Vec<(&'static str, PathBuf)> {
    let beside = root.join("data");
    match configured {
        Some(dir) if env_set || dir == beside => vec![("data", dir)],
        Some(dir) => vec![("data", dir), ("data-beside-larp", beside)],
        None => vec![("data", beside)],
    }
}

/// Log files one archive keeps besides the priority logs: `play.log` and
/// `crashes.log` are always kept, and the caps bound the file count and the
/// source bytes of everything else.
const MAX_LOG_FILES: usize = 32;
const MAX_LOG_BYTES: u64 = 16 * 1024 * 1024;

/// A log to bundle, with the mtime and size that select it.
struct LogFile {
    zip_name: String,
    path: PathBuf,
    mtime: SystemTime,
    len: u64,
    priority: bool,
}

impl LogFile {
    /// The log at `path` as `zip_name`, or nothing if it cannot be read.
    fn at(zip_name: String, path: PathBuf) -> Option<Self> {
        let meta = fs::metadata(&path).ok()?;
        Some(Self {
            priority: is_priority_log_name(&zip_name),
            zip_name,
            path,
            mtime: meta.modified().unwrap_or(UNIX_EPOCH),
            len: meta.len(),
        })
    }
}

/// The logs a bug report needs most: the main log and the crash log.
fn is_priority_log_name(zip_name: &str) -> bool {
    Path::new(zip_name).file_name().is_some_and(|name| {
        let name = name.to_string_lossy();
        name.eq_ignore_ascii_case("play.log") || name.eq_ignore_ascii_case("crashes.log")
    })
}

/// Every `*.log` in `logs/` and `bin/logs/`, under those names in the zip.
fn collect_logs(root: &Path, bin_dir: &Path) -> Vec<LogFile> {
    let mut logs = Vec::new();
    for (dir, prefix) in [(root.join("logs"), "logs"), (bin_dir.join("logs"), "bin/logs")] {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for ent in rd.flatten() {
            let path = ent.path();
            if !path.is_file() || !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("log")) {
                continue;
            }
            let Some(name) = path.file_name().map(|name| name.to_string_lossy().into_owned()) else {
                continue;
            };
            logs.extend(LogFile::at(format!("{prefix}/{name}"), path));
        }
    }
    logs
}

/// The logs to bundle, newest first: `play.log`/`crashes.log` first and always
/// kept (each read tail-bounded, see [`PRIORITY_MAX_BYTES`]), then the rest
/// while the non-priority file count is under `max_files` and their source
/// bytes are under `max_bytes`. The caps never count a priority log, so an
/// oversized `play.log` cannot crowd out the small auxiliary logs.
fn select_logs(mut logs: Vec<LogFile>, max_files: usize, max_bytes: u64) -> Vec<LogFile> {
    logs.sort_by(|a, b| {
        b.priority
            .cmp(&a.priority)
            .then_with(|| b.mtime.cmp(&a.mtime))
            .then_with(|| a.zip_name.cmp(&b.zip_name))
    });
    let mut kept = Vec::new();
    // The caps bound only the non-priority logs: their count and source
    // bytes are tracked apart from the always-kept priority ones.
    let mut ordinary = 0usize;
    let mut bytes = 0u64;
    for log in logs {
        if log.priority {
            kept.push(log);
        } else if ordinary < max_files && bytes.saturating_add(log.len) <= max_bytes {
            bytes += log.len;
            ordinary += 1;
            kept.push(log);
        }
    }
    kept
}

pub fn run() -> Result<()> {
    let exe = std::env::current_exe().context("locating larp.exe")?;
    let bin_dir = exe.parent().unwrap_or_else(|| Path::new("."));
    let root = bin_dir.parent().unwrap_or(bin_dir);

    // 1. logs: logs\*.log, bin\logs\*.log, and each title's crashes.log.
    let mut logs = collect_logs(root, bin_dir);
    let mut data_entries = Vec::new();
    let configured = larp_core::Config::load().ok().map(|c| c.data_dir);
    let env_set = std::env::var_os("LARP_DATA_DIR").is_some_and(|v| !v.is_empty());
    for (prefix, data_dir) in data_dirs(configured, env_set, root) {
        if let Ok(rd) = fs::read_dir(&data_dir) {
            for ent in rd.flatten() {
                let sub = ent.path();
                if sub.is_dir() {
                    let title_id = sub.file_name().unwrap_or_default().to_string_lossy();
                    let crashes = sub.join("crashes.log");
                    if crashes.is_file() {
                        logs.extend(LogFile::at(format!("{prefix}/{title_id}/crashes.log"), crashes));
                    }
                    let settings = sub.join("settings.ini");
                    if settings.is_file() {
                        add_text_file(&mut data_entries, format!("{prefix}/{title_id}/settings.ini"), &settings);
                    }
                }
            }
        }
    }

    let mut entries = Vec::new();
    for log in select_logs(logs, MAX_LOG_FILES, MAX_LOG_BYTES) {
        let LogFile { zip_name, path, priority, .. } = log;
        if priority {
            add_priority_log(&mut entries, zip_name, &path);
        } else {
            add_text_file(&mut entries, zip_name, &path);
        }
    }

    // 2. options.ini & controls.ini
    let options = root.join("options.ini");
    if options.is_file() {
        add_text_file(&mut entries, "options.ini".to_owned(), &options);
    }
    let explicit = std::env::var("LARP_CONTROLS_INI").ok();
    if let Some(controls) = controls_file(explicit.as_deref(), root, bin_dir, std::env::current_dir().ok().as_deref()) {
        add_text_file(&mut entries, "controls.ini".to_owned(), &controls);
    }

    // 3. data\*\settings.ini (each title's crashes.log joined the logs above)
    entries.extend(data_entries);

    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let out_dir = if root.join("logs").is_dir() {
        root.join("logs")
    } else {
        root.to_path_buf()
    };
    let zip_path = write_zip_unique(&out_dir, stamp, &entries)?;

    for (name, _) in &entries {
        println!("in the zip: {name}");
    }
    if entries.is_empty() {
        println!("No log files found yet.");
    }
    let kb = fs::metadata(&zip_path)
        .map_or(0, |m| m.len())
        .div_ceil(1024);
    println!("Logs zipped ({kb} KB): {}", zip_path.display());
    println!("Review the ZIP before sharing. File names and other personal information may remain.");
    Ok(())
}

#[cfg(test)]
mod zip_path_tests {
    use super::{
        next_zip_path, validate_zip_sizes, write_zip, write_zip_unique, write_zip_unique_with,
    };

    /// The checked-arithmetic guard must not change a byte for valid inputs:
    /// two small Store entries, with the exact bytes the format prescribes
    /// (signatures, sizes, offsets 37 and 77, central dir of 102 bytes, EOCD).
    #[test]
    fn write_zip_bytes_match_the_store_format_for_valid_entries() {
        let dir = std::env::temp_dir().join(format!("larp-zip-golden-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("golden.zip");
        let entries = vec![
            ("a.txt".to_owned(), b"hi".to_vec()),
            ("b.txt".to_owned(), b"there".to_vec()),
        ];
        write_zip(&dest, &entries).unwrap();
        let zip = std::fs::read(&dest).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();

        let local = |name: &[u8], data: &[u8]| -> Vec<u8> {
            let mut v = Vec::new();
            v.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
            v.extend_from_slice(&20u16.to_le_bytes()); // version needed
            v.extend_from_slice(&(1u16 << 11).to_le_bytes()); // UTF-8 names
            v.extend_from_slice(&0u16.to_le_bytes()); // method = Store
            v.extend_from_slice(&0u16.to_le_bytes()); // mod time
            v.extend_from_slice(&0u16.to_le_bytes()); // mod date
            v.extend_from_slice(&super::crc32(data).to_le_bytes());
            v.extend_from_slice(&(data.len() as u32).to_le_bytes());
            v.extend_from_slice(&(data.len() as u32).to_le_bytes());
            v.extend_from_slice(&(name.len() as u16).to_le_bytes());
            v.extend_from_slice(&0u16.to_le_bytes()); // extra len
            v.extend_from_slice(name);
            v
        };
        let central = |name: &[u8], data: &[u8], offset: u32| -> Vec<u8> {
            let mut v = Vec::new();
            v.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
            v.extend_from_slice(&20u16.to_le_bytes()); // version made by
            v.extend_from_slice(&20u16.to_le_bytes()); // version needed
            v.extend_from_slice(&(1u16 << 11).to_le_bytes()); // UTF-8 names
            v.extend_from_slice(&0u16.to_le_bytes()); // method = Store
            v.extend_from_slice(&0u16.to_le_bytes()); // mod time
            v.extend_from_slice(&0u16.to_le_bytes()); // mod date
            v.extend_from_slice(&super::crc32(data).to_le_bytes());
            v.extend_from_slice(&(data.len() as u32).to_le_bytes());
            v.extend_from_slice(&(data.len() as u32).to_le_bytes());
            v.extend_from_slice(&(name.len() as u16).to_le_bytes());
            v.extend_from_slice(&0u16.to_le_bytes()); // extra len
            v.extend_from_slice(&0u16.to_le_bytes()); // comment len
            v.extend_from_slice(&0u16.to_le_bytes()); // disk start
            v.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
            v.extend_from_slice(&0u32.to_le_bytes()); // external attrs
            v.extend_from_slice(&offset.to_le_bytes());
            v.extend_from_slice(name);
            v
        };
        let mut want = Vec::new();
        want.extend(local(b"a.txt", b"hi"));
        want.extend(b"hi"); // entry 1 starts at 0, ends at offset 37
        want.extend(local(b"b.txt", b"there"));
        want.extend(b"there"); // entry 2 starts at 37, ends at offset 77
        want.extend(central(b"a.txt", b"hi", 0));
        want.extend(central(b"b.txt", b"there", 37));
        want.extend_from_slice(&0x0605_4B50u32.to_le_bytes()); // EOCD
        want.extend_from_slice(&0u16.to_le_bytes()); // disk number
        want.extend_from_slice(&0u16.to_le_bytes()); // start disk
        want.extend_from_slice(&2u16.to_le_bytes()); // entries on disk
        want.extend_from_slice(&2u16.to_le_bytes()); // total entries
        want.extend_from_slice(&102u32.to_le_bytes()); // central dir size
        want.extend_from_slice(&77u32.to_le_bytes()); // central dir offset
        want.extend_from_slice(&0u16.to_le_bytes()); // comment len
        assert_eq!(zip, want, "the zip bytes for valid entries are unchanged");
    }

    /// Sizes that cannot be represented in a 32-bit zip are rejected, not
    /// silently truncated by the `as u32` casts they replace.
    #[test]
    fn oversized_entries_are_rejected_instead_of_truncated() {
        // A size past u32::MAX: rejected (pre-fix this truncated to 16).
        let huge: usize = (1usize << 32) + 16;
        let error = validate_zip_sizes(&[("big.log", huge)]).unwrap_err();
        assert!(error.to_string().contains("big.log"), "{error}");
        // The largest size that still fits exactly, with its header bytes: ok.
        let fits = u32::MAX as usize - 30 - "max.log".len();
        assert!(validate_zip_sizes(&[("max.log", fits)]).is_ok());
        // u32::MAX alone pushes the running offset past u32::MAX: rejected.
        assert!(validate_zip_sizes(&[("max.log", u32::MAX as usize)]).is_err());
    }

    /// The 16-bit name-length field (`name_bytes.len() as u16`) must not
    /// truncate: names longer than u16::MAX bytes are rejected.
    #[test]
    fn oversized_names_are_rejected_instead_of_truncated() {
        // u16::MAX bytes of 'a': the largest name that fits, ok.
        let max_name = "a".repeat(u16::MAX as usize);
        let max_data = u32::MAX as usize - 30 - max_name.len();
        assert!(validate_zip_sizes(&[(&max_name, max_data)]).is_ok());
        // One byte longer: the header's u16 name length would wrap to 0.
        let over_name = "a".repeat(u16::MAX as usize + 1);
        let error = validate_zip_sizes(&[(&over_name, 1)]).unwrap_err();
        assert!(error.to_string().contains("u16::MAX"), "{error}");
    }

    /// The EOCD entry counts are 16-bit: more than u16::MAX entries are
    /// rejected instead of wrapping the count.
    #[test]
    fn too_many_entries_are_rejected_instead_of_truncated() {
        // u16::MAX tiny entries: the count still fits, ok.
        let max_entries: Vec<(&str, usize)> =
            (0..u16::MAX).map(|_| ("e", 0)).collect();
        assert_eq!(max_entries.len(), usize::from(u16::MAX));
        assert!(validate_zip_sizes(&max_entries).is_ok());
        // One entry more: `entries.len() as u16` would wrap to 0.
        let over_entries: Vec<(&str, usize)> =
            (0..=u16::MAX).map(|_| ("e", 0)).collect();
        let error = validate_zip_sizes(&over_entries).unwrap_err();
        assert!(error.to_string().contains("u16::MAX"), "{error}");
    }

    /// The EOCD central-directory size is 32-bit: a directory past u32::MAX
    /// bytes is rejected instead of truncating `central.len() as u32`.
    #[test]
    fn oversized_central_directory_is_rejected_instead_of_truncated() {
        // u16::MAX entries whose running local offset (65535 * 65530 ≈
        // 4.2945 GB) stays within u32::MAX, but whose central directory
        // (65535 * 65546 bytes) does not: only the central check can catch
        // this, so the message must name the central directory.
        let big_name = "b".repeat(65_500);
        let entries: Vec<(&str, usize)> = vec![(&big_name, 0); u16::MAX as usize];
        let error = validate_zip_sizes(&entries).unwrap_err();
        assert!(
            error.to_string().contains("central directory"),
            "{error}"
        );
    }

    #[test]
    fn zip_path_uses_a_suffix_instead_of_replacing_an_existing_archive() {
        let dir = std::env::temp_dir().join(format!("larp-zip-path-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let first = next_zip_path(&dir, 42);
        assert_eq!(first.file_name().unwrap(), "larp-logs-42.zip");
        std::fs::write(&first, b"keep this archive").unwrap();

        let second = next_zip_path(&dir, 42);
        assert_eq!(second.file_name().unwrap(), "larp-logs-42-1.zip");
        std::fs::write(&second, b"keep this archive too").unwrap();

        let third = next_zip_path(&dir, 42);
        assert_eq!(third.file_name().unwrap(), "larp-logs-42-2.zip");
        assert_eq!(std::fs::read(&first).unwrap(), b"keep this archive");
        assert_eq!(std::fs::read(&second).unwrap(), b"keep this archive too");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn unique_writer_skips_names_claimed_before_it_starts() {
        let dir = std::env::temp_dir().join(format!("larp-zip-race-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let first = dir.join("larp-logs-42.zip");
        let second = dir.join("larp-logs-42-1.zip");
        std::fs::write(&first, b"first").unwrap();
        std::fs::write(&second, b"second").unwrap();

        let path = write_zip_unique(&dir, 42, &[]).unwrap();
        assert_eq!(path.file_name().unwrap(), "larp-logs-42-2.zip");
        assert_eq!(std::fs::read(first).unwrap(), b"first");
        assert_eq!(std::fs::read(second).unwrap(), b"second");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn unique_writer_retries_when_another_process_claims_the_name() {
        let dir = std::env::temp_dir().join(format!("larp-zip-race-retry-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut attempts = 0;
        let path = write_zip_unique_with(&dir, 42, &[], |dest, entries| {
            attempts += 1;
            if attempts == 1 {
                std::fs::write(dest, b"created by racing process").unwrap();
                return Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists).into());
            }
            write_zip(dest, entries)
        })
        .unwrap();

        assert_eq!(attempts, 2);
        assert_eq!(path.file_name().unwrap(), "larp-logs-42-1.zip");
        assert_eq!(
            std::fs::read(dir.join("larp-logs-42.zip")).unwrap(),
            b"created by racing process"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn write_zip_never_truncates_an_existing_archive() {
        let dir = std::env::temp_dir().join(format!("larp-zip-create-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("existing.zip");
        std::fs::write(&dest, b"keep this archive").unwrap();

        assert!(write_zip(&dest, &[]).is_err());
        assert_eq!(std::fs::read(&dest).unwrap(), b"keep this archive");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[cfg(test)]
mod encoding_tests {
    use super::{add_text_file, decode_text};

    #[test]
    fn unicode_entry_names_are_marked_as_utf8_in_both_headers() {
        let name = "logs/日本語.log";
        let dest = std::env::temp_dir().join(format!("larp-zip-utf8-{}.zip", std::process::id()));
        super::write_zip(&dest, &[(name.to_owned(), Vec::new())]).unwrap();
        let zip = std::fs::read(&dest).unwrap();
        std::fs::remove_file(dest).unwrap();
        let central = 30 + name.len();
        for (flags, filename) in [(6, 30), (central + 8, central + 46)] {
            assert_ne!(u16::from_le_bytes([zip[flags], zip[flags + 1]]) & (1 << 11), 0);
            assert_eq!(&zip[filename..filename + name.len()], name.as_bytes());
        }
    }

    #[test]
    fn same_named_logs_keep_their_source_directories() {
        let root = std::env::temp_dir().join(format!("larp-log-paths-{}", std::process::id()));
        let bin = root.join("bin");
        for (dir, data) in [(&root, "root"), (&bin, "bin")] {
            std::fs::create_dir_all(dir.join("logs")).unwrap();
            std::fs::write(dir.join("logs/play.log"), data).unwrap();
        }
        let mut logs = super::collect_logs(&root, &bin);
        logs.sort_by(|a, b| a.zip_name.cmp(&b.zip_name));
        let kept = super::select_logs(logs, 32, u64::MAX);
        let mut entries: Vec<(String, String)> = kept
            .iter()
            .map(|log| (log.zip_name.clone(), std::fs::read_to_string(&log.path).unwrap()))
            .collect();
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(
            entries,
            [
                ("bin/logs/play.log".to_owned(), "bin".to_owned()),
                ("logs/play.log".to_owned(), "root".to_owned()),
            ]
        );
    }

    /// A play.log written as UTF-16 LE (with its byte order mark) goes into
    /// the zip, decoded, with the profile path in it redacted. It was left
    /// out before: `fs::read_to_string` refused it and nothing said so.
    #[test]
    fn a_utf16_play_log_is_included_and_redacted() {
        let text = r"INFO mods: C:\Users\Example Name\Larp\bin\larp.exe".to_owned()
            + "\r\nERROR device removed\r\n";
        let mut bytes = vec![0xFF, 0xFE];
        bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        let dir = std::env::temp_dir().join(format!("larp-ziplogs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        let path = dir.join("play.log");
        std::fs::write(&path, &bytes).expect("the log written");
        let mut entries = Vec::new();
        add_text_file(&mut entries, "logs/play.log".to_owned(), &path);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(entries.len(), 1, "the log is in the zip");
        let got = String::from_utf8(entries[0].1.clone()).expect("UTF-8 in the zip");
        assert_eq!(
            got,
            r"INFO mods: C:\Users\<user>\Larp\bin\larp.exe".to_owned()
                + "\r\nERROR device removed\r\n"
        );
    }

    #[test]
    fn every_encoding_decodes() {
        let be: Vec<u8> = [0xFE, 0xFF]
            .into_iter()
            .chain("é ok".encode_utf16().flat_map(u16::to_be_bytes))
            .collect();
        assert_eq!(decode_text(&be), "é ok", "UTF-16 BE");
        // Cut off after an odd byte, and a lone surrogate: each a U+FFFD.
        assert_eq!(
            decode_text(&[0xFF, 0xFE, b'o', 0, b'k', 0, b'!']),
            "ok\u{FFFD}"
        );
        assert_eq!(decode_text(&[0xFF, 0xFE, 0x00, 0xD8, b'a', 0]), "\u{FFFD}a");
        assert_eq!(
            decode_text(b"\xEF\xBB\xBFkey = 1"),
            "key = 1",
            "UTF-8 without its mark"
        );
        assert_eq!(decode_text("plain é".as_bytes()), "plain é");
        // A code-page byte (0xE9, é in Windows-1252) is replaced, the rest kept.
        assert_eq!(
            decode_text(b"caf\xE9 crash at +0x19f4f58"),
            "caf\u{FFFD} crash at +0x19f4f58"
        );
    }
}

#[cfg(test)]
mod priority_read_tests {
    use super::{PRIORITY_MAX_BYTES, add_priority_log, add_priority_log_with, truncated_marker};
    use std::io::Write;
    use std::path::PathBuf;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("larp-ziplogs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        dir
    }

    /// A priority log that fits is bundled whole, like any text entry: no
    /// marker, and the profile path in it is still redacted.
    #[test]
    fn a_small_priority_log_is_unchanged_and_unmarked() {
        let dir = scratch("priority-small");
        let path = dir.join("play.log");
        std::fs::write(
            &path,
            "INFO start C:\\Users\\Example Name\\Larp\\bin\\larp.exe\r\nERROR device removed\r\n",
        )
        .unwrap();
        let mut entries = Vec::new();
        add_priority_log(&mut entries, "logs/play.log".to_owned(), &path);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(entries.len(), 1);
        let got = String::from_utf8(entries[0].1.clone()).unwrap();
        assert!(!got.contains("zip-logs: truncated"), "{got}");
        assert_eq!(
            got,
            "INFO start C:\\Users\\<user>\\Larp\\bin\\larp.exe\r\nERROR device removed\r\n"
        );
    }

    /// A priority log larger than `PRIORITY_MAX_BYTES` is bundled as its last
    /// `PRIORITY_MAX_BYTES` bytes, marked first, decoded and redacted: the
    /// head is gone, the tail (where a crash lands) and its redaction are not.
    #[test]
    fn an_oversized_priority_log_is_a_marked_tail_with_redaction() {
        const HEAD: &str = "HEAD-ONLY line that must not survive\r\n";
        const TAIL: &str = "TAIL-CONTENT C:\\Users\\Example Name\\crash.dmp\r\n";
        let dir = scratch("priority-tail");
        let path = dir.join("play.log");
        {
            let mut file = std::fs::File::create(&path).unwrap();
            file.write_all(HEAD.as_bytes()).unwrap();
            let chunk = [b'B'; 64 * 1024];
            let mut left = PRIORITY_MAX_BYTES - TAIL.len() as u64;
            while left > 0 {
                let n = left.min(chunk.len() as u64) as usize;
                file.write_all(&chunk[..n]).unwrap();
                left -= n as u64;
            }
            file.write_all(TAIL.as_bytes()).unwrap();
        }
        let mut entries = Vec::new();
        add_priority_log(&mut entries, "logs/play.log".to_owned(), &path);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(entries.len(), 1);
        let got = String::from_utf8(entries[0].1.clone()).unwrap();
        assert_eq!(
            truncated_marker(),
            "[zip-logs: truncated to the last 32 MiB of this log]\n"
        );
        assert!(got.starts_with(&truncated_marker()), "{:?}", &got[..64]);
        assert!(!got.contains("HEAD-ONLY"), "the head is not bundled");
        assert!(got.contains("TAIL-CONTENT"), "the tail is bundled");
        assert!(
            got.ends_with("TAIL-CONTENT C:\\Users\\<user>\\crash.dmp\r\n"),
            "{:?}",
            &got[got.len() - 64..]
        );
    }

    /// A UTF-16 LE priority log cut mid-file keeps its byte order mark and
    /// starts on a code-unit boundary: the tail decodes to text, not NUL
    /// between every character, so the profile path in it is still redacted.
    #[test]
    fn an_oversized_utf16le_tail_keeps_its_bom_and_redaction() {
        // Odd on purpose: the tail must round up to an even file offset.
        const LIMIT: u64 = 511;
        let mut text = String::from("HEAD-ONLY line that must not survive\r\n");
        text.push_str(&"x".repeat(600));
        text.push_str("\r\nTAIL-CONTENT C:\\Users\\Example Name\\crash.dmp\r\n");
        let mut bytes = vec![0xFF, 0xFE];
        bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        let dir = scratch("priority-utf16le");
        let path = dir.join("play.log");
        std::fs::write(&path, &bytes).unwrap();
        let mut entries = Vec::new();
        add_priority_log_with(&mut entries, "logs/play.log".to_owned(), &path, LIMIT);
        let (tail, cut) = super::read_log_tail(&path, LIMIT).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(cut);
        assert_eq!(&tail[..2], [0xFF, 0xFE], "the byte order mark is kept");
        assert!(
            super::decode_text(&tail[2..]).contains('\0'),
            "without the mark the same tail would be NUL-interleaved"
        );
        assert_eq!(entries.len(), 1);
        let got = String::from_utf8(entries[0].1.clone()).expect("UTF-8 in the zip");
        assert!(got.starts_with(&truncated_marker()), "{got}");
        assert!(!got.contains("HEAD-ONLY"), "the head is not bundled");
        assert!(got.contains("TAIL-CONTENT"), "the tail is bundled");
        assert!(got.contains("C:\\Users\\<user>\\crash.dmp"), "{got}");
        assert!(
            !got[truncated_marker().len()..].contains('\0'),
            "no NUL-interleaved UTF-16 garbage: {got}"
        );
    }

    /// The same for a UTF-16 BE log.
    #[test]
    fn an_oversized_utf16be_tail_keeps_its_bom_and_redaction() {
        const LIMIT: u64 = 512;
        let mut text = String::from("HEAD-ONLY line that must not survive\r\n");
        text.push_str(&"x".repeat(600));
        text.push_str("\r\nTAIL-CONTENT C:\\Users\\Example Name\\crash.dmp\r\n");
        let mut bytes = vec![0xFE, 0xFF];
        bytes.extend(text.encode_utf16().flat_map(u16::to_be_bytes));
        let dir = scratch("priority-utf16be");
        let path = dir.join("play.log");
        std::fs::write(&path, &bytes).unwrap();
        let mut entries = Vec::new();
        add_priority_log_with(&mut entries, "logs/play.log".to_owned(), &path, LIMIT);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(entries.len(), 1);
        let got = String::from_utf8(entries[0].1.clone()).expect("UTF-8 in the zip");
        assert!(got.starts_with(&truncated_marker()), "{got}");
        assert!(!got.contains("HEAD-ONLY"), "the head is not bundled");
        assert!(got.contains("TAIL-CONTENT"), "the tail is bundled");
        assert!(got.contains("C:\\Users\\<user>\\crash.dmp"), "{got}");
        assert!(
            !got[truncated_marker().len()..].contains('\0'),
            "no NUL-interleaved UTF-16 garbage: {got}"
        );
    }

    /// A cut UTF-8 log starts after the first line break in the tail, so the
    /// entry does not begin with half a line.
    #[test]
    fn a_utf8_tail_starts_at_a_line_boundary() {
        const LIMIT: u64 = 100;
        let text: String = (0..100).map(|i| format!("line-{i:03}\n")).collect();
        assert_eq!(text.len(), 900);
        let dir = scratch("priority-utf8-lines");
        let path = dir.join("play.log");
        std::fs::write(&path, &text).unwrap();
        let mut entries = Vec::new();
        add_priority_log_with(&mut entries, "logs/play.log".to_owned(), &path, LIMIT);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(entries.len(), 1);
        let got = String::from_utf8(entries[0].1.clone()).expect("UTF-8 in the zip");
        assert!(got.starts_with(&truncated_marker()), "{got}");
        let body = &got[truncated_marker().len()..];
        // The 100-byte tail starts at byte 800, 8 bytes into line 88.
        assert!(body.starts_with("line-089\n"), "{body:?}");
        assert!(body.ends_with("line-099\n"), "{body:?}");
    }
}

#[cfg(test)]
mod place_tests {
    use super::{controls_file, data_dirs};
    use std::path::{Path, PathBuf};

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("larp-ziplogs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        dir
    }

    /// The controls file larp loads, in larp's order: `LARP_CONTROLS_INI`,
    /// beside the folder of `bin`, the title's data folder there, then `bin`.
    #[test]
    fn the_controls_file_is_the_one_larp_reads() {
        let root = scratch("controls");
        let bin = root.join("bin");
        let title = root.join("data").join("7952987A");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&title).unwrap();
        assert_eq!(controls_file(None, &root, &bin, None), None);
        // The working folder comes last, as in the game's loader.
        let cwd = root.join("cwd");
        std::fs::create_dir_all(&cwd).unwrap();
        std::fs::write(cwd.join("controls.ini"), "w").unwrap();
        assert_eq!(controls_file(None, &root, &bin, Some(&cwd)), Some(cwd.join("controls.ini")));
        std::fs::write(bin.join("controls.ini"), "a").unwrap();
        assert_eq!(controls_file(None, &root, &bin, None), Some(bin.join("controls.ini")));
        assert_eq!(controls_file(None, &root, &bin, Some(&cwd)), Some(bin.join("controls.ini")));
        std::fs::write(title.join("controls.ini"), "b").unwrap();
        assert_eq!(controls_file(None, &root, &bin, None), Some(title.join("controls.ini")));
        std::fs::write(root.join("controls.ini"), "c").unwrap();
        assert_eq!(controls_file(None, &root, &bin, None), Some(root.join("controls.ini")));
        let elsewhere = root.join("mine.ini");
        std::fs::write(&elsewhere, "d").unwrap();
        let given = format!(" {} ", elsewhere.display());
        assert_eq!(controls_file(Some(&given), &root, &bin, None), Some(elsewhere.clone()));
        // A path given that is not there: larp goes on to its own places.
        let missing = root.join("missing.ini").display().to_string();
        assert_eq!(controls_file(Some(&missing), &root, &bin, None), Some(root.join("controls.ini")));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Without `LARP_DATA_DIR` larp keeps its data in the user's folder
    /// (`larp_core::Config`): that one is taken, and the folder beside larp
    /// too, as the launchers use it. With the variable, that folder only.
    #[test]
    fn the_data_folders_are_the_ones_larp_writes() {
        let root = Path::new("L:/Larp");
        let user = PathBuf::from("U:/AppData/Local/larp/data");
        assert_eq!(
            data_dirs(Some(user.clone()), false, root),
            vec![("data", user.clone()), ("data-beside-larp", root.join("data"))]
        );
        let set = PathBuf::from("D:/saves");
        assert_eq!(data_dirs(Some(set.clone()), true, root), vec![("data", set)]);
        // The launchers point the variable beside larp: one folder, once.
        assert_eq!(data_dirs(Some(root.join("data")), false, root), vec![("data", root.join("data"))]);
        assert_eq!(data_dirs(None, false, root), vec![("data", root.join("data"))]);
    }
}

#[cfg(test)]
mod ziplogs_tests {
    use super::{CRC32_TABLE, LogFile, MAX_LOG_BYTES, crc32, is_priority_log_name, select_logs};
    use std::path::PathBuf;
    use std::time::{Duration, UNIX_EPOCH};

    fn log(zip_name: &str, mtime_secs: u64, len: u64) -> LogFile {
        LogFile {
            zip_name: zip_name.to_owned(),
            path: PathBuf::from(zip_name),
            mtime: UNIX_EPOCH + Duration::from_secs(mtime_secs),
            len,
            priority: is_priority_log_name(zip_name),
        }
    }

    fn names(kept: &[LogFile]) -> Vec<&str> {
        kept.iter().map(|l| l.zip_name.as_str()).collect()
    }

    /// Logs are kept newest first.
    #[test]
    fn logs_are_selected_newest_first() {
        let logs = vec![
            log("logs/a.log", 10, 1),
            log("logs/b.log", 30, 1),
            log("logs/c.log", 20, 1),
        ];
        assert_eq!(names(&select_logs(logs, 10, u64::MAX)), ["logs/b.log", "logs/c.log", "logs/a.log"]);
    }

    /// play.log and crashes.log are kept before everything else and are never
    /// dropped by the caps; the rest is dropped from the oldest when either
    /// cap is reached.
    #[test]
    fn play_and_crashes_are_kept_first_and_the_caps_drop_the_oldest() {
        let logs = vec![
            log("logs/old.log", 10, 60),
            log("logs/new.log", 30, 60),
            log("logs/mid.log", 20, 60),
        ];
        let kept = select_logs(logs, 10, 130);
        assert_eq!(names(&kept), ["logs/new.log", "logs/mid.log"]);

        let logs = vec![
            log("logs/old.log", 10, 60),
            log("logs/new.log", 30, 60),
            log("logs/mid.log", 20, 60),
        ];
        assert_eq!(names(&select_logs(logs, 2, u64::MAX)), ["logs/new.log", "logs/mid.log"]);

        let logs = vec![
            log("logs/other.log", 300, 100),
            log("logs/play.log", 200, 100),
            log("data/7952987A/crashes.log", 100, 100),
        ];
        let kept = select_logs(logs, 1, 50);
        assert_eq!(names(&kept), ["logs/play.log", "data/7952987A/crashes.log"]);
    }

    /// A priority log larger than the whole byte cap is still kept (it is
    /// read tail-bounded), and it does not consume the cap: the small
    /// auxiliary log is selected too. Before, the oversized play.log added
    /// its length to the cap and every auxiliary log was dropped.
    #[test]
    fn an_oversized_priority_log_does_not_crowd_out_auxiliary_logs() {
        let logs = vec![
            log("logs/play.log", 100, MAX_LOG_BYTES * 4),
            log("logs/small.log", 50, 1024),
        ];
        let kept = select_logs(logs, 1, MAX_LOG_BYTES);
        assert_eq!(names(&kept), ["logs/play.log", "logs/small.log"]);
    }

    /// The standard CRC-32 known answers, from the table and from bytes.
    #[test]
    fn crc32_matches_the_standard_known_answers() {
        assert_eq!(crc32(b""), 0);
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b"hello"), 0x3610_A686);
        assert_eq!(
            crc32(b"The quick brown fox jumps over the lazy dog"),
            0x414F_A339
        );
    }

    #[test]
    fn the_crc_table_holds_the_standard_reflected_polynomial_entries() {
        assert_eq!(CRC32_TABLE[0], 0);
        assert_eq!(CRC32_TABLE[1], 0x7707_3096);
        assert_eq!(CRC32_TABLE[2], 0xEE0E_612C);
        assert_eq!(CRC32_TABLE[255], 0x2D02_EF8D);
    }
}
