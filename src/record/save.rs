use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs;
use std::io::Write;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::core::PCWSTR;

/// Serializes read/append/prune access to the fallback discard ledger across background
/// startup recovery and active recording discard operations.
static DISCARD_LEDGER_LOCK: Mutex<()> = Mutex::new(());

/// Minimum free disk space required before starting a new recording (100 MiB).
pub const MIN_FREE_DISK_BYTES: u64 = 100 * 1024 * 1024;

const MAX_COLLISION_SUFFIX: u32 = 999;

/// Resolves the recordings directory from config, defaulting to `%USERPROFILE%\Videos\Reticle`.
pub fn resolve_recordings_dir(configured: Option<&str>) -> Result<PathBuf, String> {
    if let Some(raw) = configured {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return Ok(PathBuf::from(trimmed));
        }
    }

    if let Some(profile) = std::env::var_os("USERPROFILE") {
        return Ok(PathBuf::from(profile).join("Videos").join("Reticle"));
    }

    std::env::current_dir()
        .map_err(|e| format!("could not determine a default recordings directory: {e}"))
}

/// Returns free bytes available to the caller on the volume backing `dir`.
///
/// If `dir` does not yet exist, walks up to the nearest existing ancestor so the check
/// works before directory creation without modifying the filesystem.
pub fn check_free_disk_space(dir: &Path) -> Result<u64, String> {
    let mut probe = dir;
    while !probe.exists() {
        match probe.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => probe = parent,
            _ => break,
        }
    }

    let fallback;
    let query_path = if probe.as_os_str().is_empty() {
        fallback = std::env::current_dir()
            .map_err(|e| format!("failed to resolve directory for disk space check: {e}"))?;
        fallback.as_path()
    } else {
        probe
    };

    let wide = to_wide_null(query_path.as_os_str());
    let mut free_available: u64 = 0;

    // SAFETY: `wide` is null-terminated and lives for the duration of the call;
    // `free_available` is a valid aligned stack `u64`.
    unsafe { GetDiskFreeSpaceExW(PCWSTR(wide.as_ptr()), Some(&mut free_available), None, None) }
        .map_err(|e| format!("failed to check free disk space for {}: {e}", dir.display()))?;

    Ok(free_available)
}

/// Prepares unique `(partial_path, final_path)` output paths for a new recording.
///
/// Creates the recordings directory if needed and verifies at least
/// [`MIN_FREE_DISK_BYTES`] are available before returning.
pub fn prepare_output_paths(configured_dir: Option<&str>) -> Result<(PathBuf, PathBuf), String> {
    let dir = resolve_recordings_dir(configured_dir)?;
    fs::create_dir_all(&dir).map_err(|e| {
        format!(
            "failed to create recordings directory {}: {e}",
            dir.display()
        )
    })?;

    let free_bytes = check_free_disk_space(&dir)?;
    if free_bytes < MIN_FREE_DISK_BYTES {
        let free_mib = free_bytes / (1024 * 1024);
        let min_mib = MIN_FREE_DISK_BYTES / (1024 * 1024);
        return Err(format!(
            "not enough free disk space in {} ({free_mib} MiB available, need at least {min_mib} MiB)",
            dir.display()
        ));
    }

    unique_output_paths_in_dir(&dir, &local_timestamp_stem())
}

/// Atomically renames `partial_path` to `final_path`, verifies non-zero size, and returns byte size.
pub fn finalize_partial_file(partial_path: &Path, final_path: &Path) -> Result<u64, String> {
    let meta = fs::metadata(partial_path).map_err(|e| {
        format!(
            "failed to stat partial recording {}: {e}",
            partial_path.display()
        )
    })?;
    if meta.len() == 0 {
        return Err(format!(
            "partial recording {} is empty (0 bytes)",
            partial_path.display()
        ));
    }

    fs::rename(partial_path, final_path).map_err(|e| {
        format!(
            "failed to finalize recording {} -> {}: {e}",
            partial_path.display(),
            final_path.display()
        )
    })?;

    let final_meta = fs::metadata(final_path).map_err(|e| {
        format!(
            "failed to stat finalized recording {}: {e}",
            final_path.display()
        )
    })?;
    let size = final_meta.len();
    if size == 0 {
        return Err(format!(
            "finalized recording {} is empty (0 bytes)",
            final_path.display()
        ));
    }

    Ok(size)
}

/// Deletes a partial recording file, treating `NotFound` as success.
///
/// If deletion fails (e.g. sharing violation or permissions), attempts to rename the file outside
/// Reticle's `.mp4.part` recovery pattern; if rename also fails, writes a sibling `.discarded`
/// tombstone marker (falling back to a config-dir discard ledger if the recordings directory is
/// not writable) so startup orphan recovery cleans it up instead of resurrecting it. If marker
/// persistence also fails, the returned error warns the user explicitly.
pub fn discard_partial_file(partial_path: &Path) -> Result<(), String> {
    let ledger = default_discard_ledger_path();
    discard_partial_file_with_ledger(partial_path, ledger.as_deref().map_err(String::as_str))
}

fn discard_partial_file_with_ledger(
    partial_path: &Path,
    ledger_path: Result<&Path, &str>,
) -> Result<(), String> {
    let marker = discard_marker_path(partial_path);
    match fs::remove_file(partial_path) {
        Ok(()) => {
            let _ = fs::remove_file(&marker);
            Ok(())
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let _ = fs::remove_file(&marker);
            Ok(())
        }
        Err(err) => {
            let quarantined = quarantine_partial_file(partial_path);
            if let Some(dst) = quarantined {
                let _ = fs::remove_file(&marker);
                return Err(format!(
                    "Recording discarded, but temporary file could not be deleted ({err}). File remains at {}",
                    dst.display()
                ));
            }
            let marker_err = fs::write(&marker, b"").err();
            let ledger_err = match (&marker_err, ledger_path) {
                (None, _) => None,
                (Some(_), Ok(ledger)) => append_discard_ledger_entry(ledger, partial_path).err(),
                (Some(e), Err(path_err)) => Some(format!(
                    "marker: {e}; fallback ledger unavailable ({path_err})"
                )),
            };
            if let Some(persist_err) = ledger_err {
                return Err(format!(
                    "Recording discarded, but temporary file could not be deleted ({err}) or marked discarded ({persist_err}). Delete {} manually so startup recovery does not restore it.",
                    partial_path.display()
                ));
            }
            Err(format!(
                "Recording discarded, but temporary file could not be deleted ({err}). File remains at {}",
                partial_path.display()
            ))
        }
    }
}

fn discard_marker_path(partial_path: &Path) -> PathBuf {
    let mut os = partial_path.as_os_str().to_os_string();
    os.push(".discarded");
    PathBuf::from(os)
}

fn default_discard_ledger_path() -> Result<PathBuf, String> {
    crate::config::primary_config_dir()
        .map(|dir| dir.join("discarded_partials.txt"))
        .map_err(|err| format!("resolve discard ledger directory: {err}"))
}

fn normalize_ledger_key(path: &Path) -> String {
    crate::clipboard::strip_verbatim_prefix(path).to_ascii_lowercase()
}

fn append_discard_ledger_entry(ledger_path: &Path, partial_path: &Path) -> Result<(), String> {
    let _guard = DISCARD_LEDGER_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(parent) = ledger_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)
            .map_err(|e| format!("create ledger dir {}: {e}", parent.display()))?;
    }
    let key = normalize_ledger_key(partial_path);
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(ledger_path)
        .map_err(|e| format!("open ledger {}: {e}", ledger_path.display()))?;
    writeln!(file, "{key}").map_err(|e| format!("write ledger {}: {e}", ledger_path.display()))
}

fn load_discard_ledger_unlocked(path: &Path) -> Result<HashSet<String>, String> {
    match fs::read_to_string(path) {
        Ok(raw) => Ok(raw
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(ToOwned::to_owned)
            .collect()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(HashSet::new()),
        Err(err) => Err(format!("read discard ledger {}: {err}", path.display())),
    }
}

fn load_discard_ledger(path: &Path) -> Result<HashSet<String>, String> {
    let _guard = DISCARD_LEDGER_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    load_discard_ledger_unlocked(path)
}

fn prune_discard_ledger_entries(ledger_path: &Path, cleaned_keys: &HashSet<String>) {
    if cleaned_keys.is_empty() {
        return;
    }
    let _guard = DISCARD_LEDGER_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut current = match load_discard_ledger_unlocked(ledger_path) {
        Ok(entries) => entries,
        Err(err) => {
            log::warn!("Skipping discard ledger prune because ledger could not be read: {err}");
            return;
        }
    };
    let mut changed = false;
    for key in cleaned_keys {
        changed |= current.remove(key);
    }
    if !changed {
        return;
    }
    if current.is_empty() {
        let _ = fs::remove_file(ledger_path);
        return;
    }
    let mut sorted: Vec<&str> = current.iter().map(String::as_str).collect();
    sorted.sort_unstable();
    let mut body = sorted.join("\n");
    body.push('\n');
    if let Err(err) = crate::config::atomic_write_string(ledger_path, &body) {
        log::warn!(
            "Failed to rewrite discard ledger {}: {err}",
            ledger_path.display()
        );
    }
}

fn quarantine_partial_file(partial_path: &Path) -> Option<PathBuf> {
    let dst = unique_discarded_path(partial_path)?;
    fs::rename(partial_path, &dst).ok().map(|()| dst)
}

fn unique_discarded_path(partial_path: &Path) -> Option<PathBuf> {
    let base = partial_path
        .to_str()
        .and_then(|s| s.strip_suffix(".part"))
        .map(|prefix| format!("{prefix}.discarded"))
        .unwrap_or_else(|| format!("{}.discarded", partial_path.display()));
    let first = PathBuf::from(&base);
    if !first.exists() {
        return Some(first);
    }
    for n in 1..=999u32 {
        let candidate = PathBuf::from(format!("{base}.{n}"));
        if !candidate.exists() {
            return Some(candidate);
        }
    }
    None
}

/// Lists existing orphaned Reticle `.mp4.part` candidates in the recordings directory without
/// inspecting file contents. Call this synchronously before any recording can start in the
/// current process, then pass the snapshot to [`recover_orphaned_candidates`] off-thread.
pub fn collect_orphaned_partial_candidates(configured_dir: Option<&str>) -> Vec<PathBuf> {
    let Ok(dir) = resolve_recordings_dir(configured_dir) else {
        return Vec::new();
    };
    collect_orphaned_partial_candidates_in_dir(&dir)
}

fn collect_orphaned_partial_candidates_in_dir(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };

    let mut candidates = Vec::new();
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_file() {
            continue;
        }
        let file_name = entry.file_name();
        let Some(name_str) = file_name.to_str() else {
            continue;
        };
        if parse_reticle_partial_stem(name_str).is_some() {
            candidates.push(entry.path());
        }
    }
    candidates
}

/// Recovers or cleans up a pre-collected snapshot of orphaned `.mp4.part` files.
///
/// Never re-scans the recordings directory, so newly started live recordings cannot be touched.
pub fn recover_orphaned_candidates(candidates: Vec<PathBuf>) -> Vec<PathBuf> {
    if candidates.is_empty() {
        return Vec::new();
    }
    let ledger = default_discard_ledger_path();
    recover_orphaned_candidates_with_ledger(candidates, ledger.as_deref().map_err(String::as_str))
}

fn recover_orphaned_candidates_with_ledger(
    candidates: Vec<PathBuf>,
    ledger_path: Result<&Path, &str>,
) -> Vec<PathBuf> {
    if candidates.is_empty() {
        return Vec::new();
    }
    let ledger_path = match ledger_path {
        Ok(path) => path,
        Err(err) => {
            // Never recover orphans if the discard ledger location cannot be resolved.
            log::warn!("Deferring orphan recording recovery: {err}");
            return Vec::new();
        }
    };
    let ledger = match load_discard_ledger(ledger_path) {
        Ok(entries) => entries,
        Err(err) => {
            // Never recover orphans if discard status cannot be determined.
            log::warn!("Deferring orphan recording recovery: {err}");
            return Vec::new();
        }
    };
    let mut cleaned_ledger_keys = HashSet::new();
    let mut recovered = Vec::new();
    for path in candidates {
        let Some(dir) = path.parent() else {
            continue;
        };
        let Some(name_str) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some(base_stem) = parse_reticle_partial_stem(name_str) else {
            continue;
        };

        // Never resurrect a recording the user explicitly discarded while the file was locked.
        let marker = discard_marker_path(&path);
        let key = normalize_ledger_key(&path);
        let in_ledger = ledger.contains(&key);
        if marker.is_file() || in_ledger {
            let cleaned = match fs::remove_file(&path) {
                Ok(()) => true,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => true,
                Err(_) => quarantine_partial_file(&path).is_some(),
            };
            if cleaned {
                if marker.is_file() {
                    let _ = fs::remove_file(&marker);
                }
                if in_ledger {
                    cleaned_ledger_keys.insert(key);
                }
            }
            continue;
        }

        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }

        if meta.len() == 0 {
            let _ = fs::remove_file(&path);
            continue;
        }

        let Some(valid_len) = validate_recoverable_fmp4(&path, meta.len()) else {
            log::warn!(
                "Leaving unrecoverable partial recording untouched: {}",
                path.display()
            );
            continue;
        };

        let recovered_stem = format!("Recovered_{base_stem}");
        let Some(target) = unique_mp4_path(dir, &recovered_stem) else {
            continue;
        };

        if valid_len == meta.len() {
            if fs::rename(&path, &target).is_ok() {
                recovered.push(target);
            }
        } else if salvage_file_prefix(&path, &target, valid_len).is_ok() {
            // Preserve the original truncated `.part` bytes under a `.bak` suffix so no tail
            // bytes are lost while preventing subsequent startups from re-recovering it forever.
            if let Some(backup) = unique_backup_path(&path) {
                let _ = fs::rename(&path, &backup);
            }
            recovered.push(target);
        }
    }

    prune_discard_ledger_entries(ledger_path, &cleaned_ledger_keys);

    recovered
}

/// Scans the recordings directory for orphaned Reticle `.mp4.part` files left by a crash.
///
/// Only touches files matching Reticle's `Reticle_YYYYMMDD_HHMMSS[_N].mp4.part` naming pattern:
/// - Deletes 0-byte empty partials.
/// - Cleans up explicitly discarded partials marked with `.discarded` instead of recovering them.
/// - Validates ISO BMFF box structure (`ftyp` + `moov` + at least one complete `moof`/`mdat`
///   fragment pair) before recovering to a unique `Recovered_<stem>.mp4`.
/// - Leaves unrelated files and unrecoverable/non-fragmented `.part` files untouched.
#[allow(dead_code)]
pub fn recover_orphaned_recordings(configured_dir: Option<&str>) -> Vec<PathBuf> {
    recover_orphaned_candidates(collect_orphaned_partial_candidates(configured_dir))
}

#[cfg(test)]
fn recover_orphaned_in_dir(dir: &Path) -> Vec<PathBuf> {
    recover_orphaned_candidates(collect_orphaned_partial_candidates_in_dir(dir))
}

/// Parses strictly Reticle-owned partial names: `Reticle_YYYYMMDD_HHMMSS[_1..999].mp4.part`.
///
/// ASCII-only check guarantees UTF-8 safety on arbitrary Unicode filenames in the same directory.
fn parse_reticle_partial_stem(name: &str) -> Option<&str> {
    if !name.is_ascii() {
        return None;
    }
    const SUFFIX: &str = ".mp4.part";
    let stem_len = name.len().checked_sub(SUFFIX.len())?;
    let suffix = name.get(stem_len..)?;
    if !suffix.eq_ignore_ascii_case(SUFFIX) {
        return None;
    }
    let stem = name.get(..stem_len)?;
    let rest = stem.strip_prefix("Reticle_")?;
    let bytes = rest.as_bytes();
    // Expect `YYYYMMDD_HHMMSS` (15 bytes), optionally followed by `_<digits>`
    if bytes.len() < 15 {
        return None;
    }
    if !bytes[..8].iter().all(u8::is_ascii_digit)
        || bytes[8] != b'_'
        || !bytes[9..15].iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    if bytes.len() > 15 {
        if bytes[15] != b'_' {
            return None;
        }
        let col = &bytes[16..];
        if col.is_empty() || col.len() > 4 || !col.iter().all(u8::is_ascii_digit) {
            return None;
        }
    }
    Some(stem)
}

/// Walks top-level ISO BMFF boxes and returns the byte offset of the end of the last complete
/// `moof` + non-empty `mdat` fragment pair when `ftyp`, `moov`, and at least one complete
/// fragment are present. Returns `None` for non-fragmented/incomplete/corrupt files.
fn validate_recoverable_fmp4(path: &Path, file_len: u64) -> Option<u64> {
    use std::io::{Read, Seek, SeekFrom};

    let mut file = fs::File::open(path).ok()?;
    let mut offset: u64 = 0;
    let mut saw_ftyp = false;
    let mut saw_moov = false;
    let mut prev_was_moof = false;
    let mut complete_fragments: u32 = 0;
    let mut last_complete_end: u64 = 0;

    while offset < file_len {
        let remaining = file_len - offset;
        if remaining < 8 {
            break;
        }
        file.seek(SeekFrom::Start(offset)).ok()?;
        let mut hdr = [0u8; 8];
        file.read_exact(&mut hdr).ok()?;

        let size32 = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
        let box_type = [hdr[4], hdr[5], hdr[6], hdr[7]];

        let (box_size, header_len): (u64, u64) = match size32 {
            0 => (remaining, 8),
            1 => {
                if remaining < 16 {
                    break;
                }
                let mut ext = [0u8; 8];
                file.read_exact(&mut ext).ok()?;
                let s64 = u64::from_be_bytes(ext);
                if s64 < 16 {
                    return None;
                }
                (s64, 16)
            }
            n if n >= 8 => (u64::from(n), 8),
            _ => return None,
        };

        let box_end = offset.checked_add(box_size)?;
        if box_end > file_len {
            // Trailing box is truncated — stop walking; any prior complete fragments are salvageable.
            break;
        }

        match &box_type {
            b"ftyp" => {
                saw_ftyp = true;
                prev_was_moof = false;
            }
            b"moov" => {
                saw_moov = true;
                prev_was_moof = false;
            }
            b"moof" => {
                prev_was_moof = true;
            }
            b"mdat" => {
                if prev_was_moof && box_size > header_len {
                    complete_fragments += 1;
                    last_complete_end = box_end;
                }
                prev_was_moof = false;
            }
            _ => {
                prev_was_moof = false;
            }
        }

        offset = box_end;
    }

    if saw_ftyp && saw_moov && complete_fragments > 0 && last_complete_end > 0 {
        Some(last_complete_end)
    } else {
        None
    }
}

fn unique_backup_path(original: &Path) -> Option<PathBuf> {
    let mut base = original.as_os_str().to_os_string();
    base.push(".bak");
    let first = PathBuf::from(&base);
    if !first.exists() {
        return Some(first);
    }
    for idx in 1..=MAX_COLLISION_SUFFIX {
        let mut cand = base.clone();
        cand.push(format!(".{idx}"));
        let p = PathBuf::from(cand);
        if !p.exists() {
            return Some(p);
        }
    }
    None
}

fn salvage_file_prefix(src: &Path, dst: &Path, len: u64) -> Result<(), String> {
    use std::io::{Read, Write};

    let mut tmp_os = dst.as_os_str().to_os_string();
    tmp_os.push(format!(".salvaging.{}", std::process::id()));
    let tmp_path = PathBuf::from(tmp_os);

    let write_res: Result<(), String> = (|| {
        let mut reader = fs::File::open(src).map_err(|e| format!("open partial failed: {e}"))?;
        let mut writer = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
            .map_err(|e| format!("create salvage temp failed: {e}"))?;
        let mut remaining = len;
        let mut buf = [0u8; 64 * 1024];
        while remaining > 0 {
            let to_read = (remaining as usize).min(buf.len());
            let n = reader
                .read(&mut buf[..to_read])
                .map_err(|e| format!("read partial failed: {e}"))?;
            if n == 0 {
                return Err("unexpected EOF while salvaging recording".to_string());
            }
            writer
                .write_all(&buf[..n])
                .map_err(|e| format!("write salvaged failed: {e}"))?;
            remaining -= n as u64;
        }
        writer
            .flush()
            .map_err(|e| format!("flush salvaged failed: {e}"))?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if dst.exists() {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("salvage target already exists: {}", dst.display()));
    }

    fs::rename(&tmp_path, dst).map_err(|e| {
        let _ = fs::remove_file(&tmp_path);
        format!("publish salvaged recording failed: {e}")
    })
}

fn unique_output_paths_in_dir(dir: &Path, stem: &str) -> Result<(PathBuf, PathBuf), String> {
    let first_final = dir.join(format!("{stem}.mp4"));
    let first_partial = partial_path_for(&first_final);
    if !first_final.exists()
        && !first_partial.exists()
        && !discard_marker_path(&first_partial).exists()
    {
        return Ok((first_partial, first_final));
    }

    for idx in 1..=MAX_COLLISION_SUFFIX {
        let final_path = dir.join(format!("{stem}_{idx}.mp4"));
        let partial_path = partial_path_for(&final_path);
        if !final_path.exists()
            && !partial_path.exists()
            && !discard_marker_path(&partial_path).exists()
        {
            return Ok((partial_path, final_path));
        }
    }

    Err(format!(
        "could not allocate a unique filename for {stem} in {}",
        dir.display()
    ))
}

fn unique_mp4_path(dir: &Path, stem: &str) -> Option<PathBuf> {
    let first = dir.join(format!("{stem}.mp4"));
    if !first.exists() {
        return Some(first);
    }
    for idx in 1..=MAX_COLLISION_SUFFIX {
        let candidate = dir.join(format!("{stem}_{idx}.mp4"));
        if !candidate.exists() {
            return Some(candidate);
        }
    }
    None
}

fn partial_path_for(final_path: &Path) -> PathBuf {
    let mut os = final_path.as_os_str().to_os_string();
    os.push(".part");
    PathBuf::from(os)
}

fn local_timestamp_stem() -> String {
    // SAFETY: GetLocalTime writes into a valid stack-allocated SYSTEMTIME.
    let st = unsafe { GetLocalTime() };
    format!(
        "Reticle_{:04}{:02}{:02}_{:02}{:02}{:02}",
        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
    )
}

fn to_wide_null(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn make_temp_dir(label: &str) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "reticle_record_save_test_{label}_{}_{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn resolve_recordings_dir_trims_configured_value() {
        let dir = resolve_recordings_dir(Some("  C:\\Temp\\Recordings  ")).expect("configured");
        assert_eq!(dir, PathBuf::from(r"C:\Temp\Recordings"));
    }

    #[test]
    fn resolve_recordings_dir_ignores_blank_configured_value() {
        let dir = resolve_recordings_dir(Some("   ")).expect("default");
        assert!(dir.ends_with(Path::new("Videos").join("Reticle")) || dir.is_absolute());
    }

    #[test]
    fn unique_naming_avoids_final_and_part_collisions() {
        let dir = make_temp_dir("collisions");
        let stem = "Reticle_20261224_061800";

        let (p0, f0) = unique_output_paths_in_dir(&dir, stem).expect("first");
        assert_eq!(f0.file_name().unwrap(), "Reticle_20261224_061800.mp4");
        assert_eq!(p0.file_name().unwrap(), "Reticle_20261224_061800.mp4.part");

        // Block base via final .mp4
        fs::write(&f0, b"video").unwrap();
        let (p1, f1) = unique_output_paths_in_dir(&dir, stem).expect("second");
        assert_eq!(f1.file_name().unwrap(), "Reticle_20261224_061800_1.mp4");
        assert_eq!(
            p1.file_name().unwrap(),
            "Reticle_20261224_061800_1.mp4.part"
        );

        // Block _1 via leftover .mp4.part
        fs::write(&p1, b"partial").unwrap();
        let (_, f2) = unique_output_paths_in_dir(&dir, stem).expect("third");
        assert_eq!(f2.file_name().unwrap(), "Reticle_20261224_061800_2.mp4");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn finalize_partial_file_renames_and_returns_size() {
        let dir = make_temp_dir("finalize");
        let final_path = dir.join("clip.mp4");
        let partial_path = partial_path_for(&final_path);

        fs::write(&partial_path, b"mp4payload").unwrap();
        let size = finalize_partial_file(&partial_path, &final_path).expect("finalize");
        assert_eq!(size, 10);
        assert!(!partial_path.exists());
        assert_eq!(fs::read(&final_path).unwrap(), b"mp4payload");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn finalize_partial_file_rejects_empty_file() {
        let dir = make_temp_dir("empty");
        let final_path = dir.join("clip.mp4");
        let partial_path = partial_path_for(&final_path);

        fs::write(&partial_path, b"").unwrap();
        assert!(finalize_partial_file(&partial_path, &final_path).is_err());
        assert!(!final_path.exists());

        discard_partial_file(&partial_path).expect("discard empty partial");
        assert!(!partial_path.exists());
        discard_partial_file(&partial_path).expect("discard missing partial is ok");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn discard_partial_file_reports_locked_file_and_marker_blocks_startup_recovery() {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 0x1;
        const FILE_SHARE_WRITE: u32 = 0x2;

        let dir = make_temp_dir("discard-quarantine");
        let locked_path = dir.join("Reticle_20260412_120000.mp4.part");
        let marker_path = discard_marker_path(&locked_path);
        fs::write(&locked_path, make_valid_fmp4_bytes()).unwrap();

        // Hold an open handle without FILE_SHARE_DELETE to simulate Explorer/AV locking the file.
        let lock_handle = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(&locked_path)
            .unwrap();
        let err = discard_partial_file(&locked_path)
            .expect_err("locked partial file must propagate deletion failure");
        assert!(
            err.contains("Reticle_20260412_120000.mp4.part"),
            "error should report retained file path; got: {err}"
        );
        assert!(locked_path.exists());
        assert!(
            marker_path.exists(),
            "failed discard must write tombstone marker so restart cannot recover the file"
        );
        drop(lock_handle);

        // Next startup recovery sees the tombstone marker, refuses to resurrect the discarded
        // recording, and removes both the unlocked partial and its tombstone marker.
        assert!(
            recover_orphaned_in_dir(&dir).is_empty(),
            "startup orphan recovery must never resurrect a locked discarded recording"
        );
        assert!(!locked_path.exists());
        assert!(!marker_path.exists());
        assert!(!dir.join("Recovered_Reticle_20260412_120000.mp4").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn prestartup_candidate_snapshot_ignores_newer_live_partials() {
        let dir = make_temp_dir("prestartup-snapshot");
        let old_orphan = dir.join("Reticle_20260412_110000.mp4.part");
        fs::write(&old_orphan, make_valid_fmp4_bytes()).unwrap();

        let candidates = collect_orphaned_partial_candidates_in_dir(&dir);

        // Simulate a new live recording created AFTER startup snapshot, before background recovery runs.
        let live_partial = dir.join("Reticle_20260412_120000.mp4.part");
        fs::write(&live_partial, make_valid_fmp4_bytes()).unwrap();

        let recovered = recover_orphaned_candidates(candidates);
        assert_eq!(
            recovered,
            vec![dir.join("Recovered_Reticle_20260412_110000.mp4")]
        );
        assert!(
            live_partial.exists(),
            "background recovery must never touch a live recording created after startup"
        );
        assert!(!dir.join("Recovered_Reticle_20260412_120000.mp4").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn discard_falls_back_to_ledger_when_sibling_marker_fails_and_warns_if_both_fail() {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 0x1;
        const FILE_SHARE_WRITE: u32 = 0x2;

        let dir = make_temp_dir("discard-ledger-fallback");
        let ledger_path = dir.join("discarded_partials.txt");
        let locked_path = dir.join("Reticle_20260412_130000.mp4.part");
        let blocked_marker = discard_marker_path(&locked_path);
        fs::write(&locked_path, make_valid_fmp4_bytes()).unwrap();
        // Pre-create a directory at the sibling marker path so `fs::write(&marker, b"")` fails.
        fs::create_dir_all(&blocked_marker).unwrap();

        let lock_handle = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(&locked_path)
            .unwrap();

        // Case 1: both sibling marker and fallback ledger fail -> explicit manual-delete warning.
        let both_failed =
            discard_partial_file_with_ledger(&locked_path, Err("APPDATA unavailable"))
                .expect_err("must report marker persistence failure when no ledger available");
        assert!(
            both_failed.contains("marked discarded") && both_failed.contains("manually"),
            "expected explicit marker-failure warning; got: {both_failed}"
        );

        // Case 2: sibling marker fails, fallback ledger succeeds -> startup recovery honors ledger
        // and cleans up both the unlocked partial and the ledger file.
        let ledger_err = discard_partial_file_with_ledger(&locked_path, Ok(&ledger_path))
            .expect_err("locked discard still reports deletion error");
        assert!(
            !ledger_err.contains("marked discarded"),
            "ledger fallback succeeded so marker-failure warning should not fire; got: {ledger_err}"
        );
        assert!(ledger_path.is_file());
        drop(lock_handle);

        let candidates = collect_orphaned_partial_candidates_in_dir(&dir);
        let recovered = recover_orphaned_candidates_with_ledger(candidates, Ok(&ledger_path));
        assert!(
            recovered.is_empty(),
            "fallback ledger must block startup recovery of discarded recording"
        );
        assert!(!locked_path.exists());
        assert!(
            !ledger_path.exists(),
            "ledger file should be removed once all entries are cleaned up"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unreadable_or_unresolved_ledger_defers_recovery_and_prune_preserves_concurrent_entries() {
        use std::os::windows::fs::OpenOptionsExt;

        let dir = make_temp_dir("discard-ledger-concurrency");
        let ledger_path = dir.join("discarded_partials.txt");
        let old_discard = dir.join("Reticle_20260412_140000.mp4.part");
        let new_discard = dir.join("Reticle_20260412_150000.mp4.part");
        fs::write(&old_discard, make_valid_fmp4_bytes()).unwrap();
        fs::write(&new_discard, make_valid_fmp4_bytes()).unwrap();
        append_discard_ledger_entry(&ledger_path, &old_discard).unwrap();

        // Case 1: unresolved ledger path (e.g. APPDATA unavailable) -> must defer recovery.
        let candidates = collect_orphaned_partial_candidates_in_dir(&dir);
        let deferred_unresolved =
            recover_orphaned_candidates_with_ledger(candidates, Err("APPDATA unavailable"));
        assert!(
            deferred_unresolved.is_empty(),
            "unresolved discard ledger path must defer recovery instead of treating ledger as empty"
        );
        assert!(old_discard.exists());
        assert!(new_discard.exists());
        assert!(!dir.join("Recovered_Reticle_20260412_140000.mp4").exists());
        assert!(!dir.join("Recovered_Reticle_20260412_150000.mp4").exists());

        // Case 2: exclusive handle lock (share_mode = 0) prevents reading the ledger -> must defer recovery.
        let excl = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(&ledger_path)
            .unwrap();
        let candidates = collect_orphaned_partial_candidates_in_dir(&dir);
        let deferred = recover_orphaned_candidates_with_ledger(candidates, Ok(&ledger_path));
        assert!(
            deferred.is_empty(),
            "unreadable discard ledger must defer recovery instead of treating ledger as empty"
        );
        assert!(old_discard.exists());
        assert!(!dir.join("Recovered_Reticle_20260412_140000.mp4").exists());
        drop(excl);

        // Case 3: append a concurrent entry and prune ONLY `old_discard`: `new_discard` must survive.
        append_discard_ledger_entry(&ledger_path, &new_discard).unwrap();
        let mut cleaned = HashSet::new();
        cleaned.insert(normalize_ledger_key(&old_discard));
        prune_discard_ledger_entries(&ledger_path, &cleaned);
        let remaining = load_discard_ledger(&ledger_path).unwrap();
        assert!(!remaining.contains(&normalize_ledger_key(&old_discard)));
        assert!(
            remaining.contains(&normalize_ledger_key(&new_discard)),
            "pruning cleaned entries must preserve concurrently appended ledger entries"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    fn make_bmff_box(tag: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let total = (8 + payload.len()) as u32;
        let mut out = Vec::with_capacity(total as usize);
        out.extend_from_slice(&total.to_be_bytes());
        out.extend_from_slice(tag);
        out.extend_from_slice(payload);
        out
    }

    fn make_valid_fmp4_bytes() -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&make_bmff_box(b"ftyp", b"isom\0\0\0\x01"));
        bytes.extend_from_slice(&make_bmff_box(b"moov", b"moovdata"));
        bytes.extend_from_slice(&make_bmff_box(b"moof", b"moofdata"));
        bytes.extend_from_slice(&make_bmff_box(b"mdat", b"video-samples-payload"));
        bytes
    }

    #[test]
    fn recover_orphaned_handles_unicode_unrelated_unfinalized_and_valid_fmp4() {
        let dir = make_temp_dir("recover");

        // Regression for A1: Unicode filenames must never panic during suffix checks.
        let unicode_mp4 = dir.join("中文视频.mp4");
        let unicode_part = dir.join("测试录像.mp4.part");
        let unrelated_part = dir.join("browser_download.mp4.part");
        let empty_reticle = dir.join("Reticle_20261224_060000.mp4.part");
        let non_fmp4_reticle = dir.join("Reticle_20261224_060100.mp4.part");
        let valid_fmp4_reticle = dir.join("Reticle_20261224_060200.mp4.part");
        let truncated_fmp4_reticle = dir.join("Reticle_20261224_060300.mp4.part");
        let existing_recovered = dir.join("Recovered_Reticle_20261224_060200.mp4");

        let valid_bytes = make_valid_fmp4_bytes();
        let mut truncated_bytes = valid_bytes.clone();
        // Append an incomplete second moof box declaring 500 bytes when only 10 exist.
        truncated_bytes.extend_from_slice(&500u32.to_be_bytes());
        truncated_bytes.extend_from_slice(b"moof");
        truncated_bytes.extend_from_slice(b"ab");

        let mut regular_unfinalized = Vec::new();
        regular_unfinalized.extend_from_slice(&make_bmff_box(b"ftyp", b"isom\0\0\0\x01"));
        regular_unfinalized.extend_from_slice(&make_bmff_box(b"mdat", b"raw-no-moov-or-moof"));

        fs::write(&unicode_mp4, b"ok").unwrap();
        fs::write(&unicode_part, b"leave-me").unwrap();
        fs::write(&unrelated_part, &valid_bytes).unwrap();
        fs::write(&empty_reticle, b"").unwrap();
        fs::write(&non_fmp4_reticle, &regular_unfinalized).unwrap();
        fs::write(&valid_fmp4_reticle, &valid_bytes).unwrap();
        fs::write(&truncated_fmp4_reticle, &truncated_bytes).unwrap();
        fs::write(&existing_recovered, b"older").unwrap();

        let mut recovered = recover_orphaned_in_dir(&dir);
        recovered.sort();
        assert_eq!(recovered.len(), 2);

        let names: Vec<String> = recovered
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            names,
            vec![
                "Recovered_Reticle_20261224_060200_1.mp4",
                "Recovered_Reticle_20261224_060300.mp4",
            ]
        );

        // Both recovered files contain exact complete fMP4 bytes (truncated tail stripped).
        assert_eq!(fs::read(&recovered[0]).unwrap(), valid_bytes);
        assert_eq!(fs::read(&recovered[1]).unwrap(), valid_bytes);

        // Empty Reticle partial deleted; truncated partial preserved as `.bak`; unrelated/unicode/unfinalized untouched.
        let truncated_bak = dir.join("Reticle_20261224_060300.mp4.part.bak");
        assert!(!empty_reticle.exists());
        assert!(!valid_fmp4_reticle.exists());
        assert!(!truncated_fmp4_reticle.exists());
        assert_eq!(fs::read(&truncated_bak).unwrap(), truncated_bytes);
        assert!(unicode_mp4.exists());
        assert!(unicode_part.exists());
        assert!(unrelated_part.exists());
        assert!(non_fmp4_reticle.exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn check_free_disk_space_walks_up_missing_subdirs() {
        let dir = make_temp_dir("diskspace");
        let nested = dir.join("does_not_exist").join("deeper");
        let free = check_free_disk_space(&nested).expect("disk space");
        assert!(free > 0);
        let _ = fs::remove_dir_all(&dir);
    }
}
