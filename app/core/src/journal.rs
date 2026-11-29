//! Operation-journal validation and crash-tail recovery.
//!
//! `ops.jsonl` remains the source of truth. This module performs the one full
//! scan at open, refuses malformed middle records, and preserves a malformed
//! final record in a sidecar before truncating back to the valid prefix.

use crate::error::{codes, CutError};
use crate::mutation_request::RequestIndex;
use crate::ops::{JournalRecovery, OpRecord};
use serde::Serialize;
use std::fs::{File, Metadata, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;

// The index retains parsed records and prefix hashes in addition to the raw
// open-time buffer. Keep a generous bound for long editing histories while
// refusing project-supplied files that could exhaust the process.
pub(crate) const MAX_JOURNAL_BYTES: u64 = 128 * 1024 * 1024;
pub(crate) const MAX_RECORD_BYTES: usize = 8 * 1024 * 1024;

pub(crate) fn journal_size_error(actual: u64, limit: u64) -> CutError {
    CutError::new(
        codes::INVALID_ARGS,
        "operation journal exceeds the supported size",
        format!("ops.jsonl is {actual} bytes; the limit is {limit} bytes"),
    )
    .with_suggested_action(
        "keep this project copy unchanged; restore a smaller known-good copy or use project repair tooling to inspect the journal",
    )
}

fn record_size_error(offset: usize, actual: usize) -> CutError {
    CutError::new(
        codes::INVALID_ARGS,
        "operation journal contains an oversized record",
        format!("ops.jsonl byte {offset}: record is {actual} bytes; the limit is {MAX_RECORD_BYTES} bytes"),
    )
    .with_suggested_action(
        "keep this project copy unchanged; restore a known-good copy or use project repair tooling to inspect the record",
    )
}

fn ensure_newline_room(byte_len: u64, limit: u64) -> Result<(), CutError> {
    if byte_len >= limit {
        return Err(journal_size_error(byte_len.saturating_add(1), limit));
    }
    Ok(())
}

pub(crate) struct JournalScan {
    pub next_seq: u64,
    pub recovery: Option<JournalRecovery>,
    pub requests: RequestIndex,
    /// Strictly parsed records retained by the open-time scan. The in-memory
    /// journal index adopts these as its immutable replay view.
    pub records: Vec<OpRecord>,
}

#[derive(Serialize)]
struct RecoveryNote<'a> {
    schema: &'static str,
    journal: &'a str,
    discarded_start: u64,
    discarded_end: u64,
    quarantine_file: &'a str,
    cause: &'a str,
}

struct ParsedJournal {
    records: Vec<OpRecord>,
    torn_tail: Option<(usize, String)>,
}

fn trimmed(line: &[u8]) -> &[u8] {
    let Some(first) = line.iter().position(|byte| !byte.is_ascii_whitespace()) else {
        return &[];
    };
    let last = line
        .iter()
        .rposition(|byte| !byte.is_ascii_whitespace())
        .expect("a first non-whitespace byte has a last byte");
    &line[first..=last]
}

fn has_nonempty_line(bytes: &[u8]) -> bool {
    bytes
        .split(|byte| *byte == b'\n')
        .any(|line| !trimmed(line).is_empty())
}

fn corrupt_middle(offset: usize, cause: &serde_json::Error) -> CutError {
    CutError::new(
        codes::INVALID_ARGS,
        "operation journal contains a malformed middle record",
        format!("ops.jsonl byte {offset}: {cause}"),
    )
    .with_suggested_action(
        "do not append or truncate the journal; restore a known-good project copy or inspect it with project repair tooling",
    )
}

fn parse(bytes: &[u8]) -> Result<ParsedJournal, CutError> {
    let mut records = Vec::new();
    let mut start = 0usize;
    while start < bytes.len() {
        let newline = bytes[start..].iter().position(|byte| *byte == b'\n');
        let end = newline.map_or(bytes.len(), |relative| start + relative);
        let next = newline.map_or(bytes.len(), |_| end + 1);
        if end - start > MAX_RECORD_BYTES {
            return Err(record_size_error(start, end - start));
        }
        let line = trimmed(&bytes[start..end]);
        if !line.is_empty() {
            match serde_json::from_slice::<OpRecord>(line) {
                Ok(record) => records.push(record),
                Err(cause) if has_nonempty_line(&bytes[next..]) => {
                    return Err(corrupt_middle(start, &cause));
                }
                Err(cause) => {
                    return Ok(ParsedJournal {
                        records,
                        torn_tail: Some((start, cause.to_string())),
                    });
                }
            }
        }
        start = next;
    }
    Ok(ParsedJournal {
        records,
        torn_tail: None,
    })
}

fn sync_parent(path: &Path) {
    if let Some(parent) = path.parent() {
        if let Ok(dir) = File::open(parent) {
            let _ = dir.sync_all();
        }
    }
}

fn same_file(left: &Metadata, right: &Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        left.dev() == right.dev() && left.ino() == right.ino()
    }
    #[cfg(not(unix))]
    {
        left.len() == right.len() && left.modified().ok() == right.modified().ok()
    }
}

/// Whether the opened journal has exactly one name. Read from the handle, so
/// it is the file actually opened; on Windows the link count is not in std
/// metadata and comes from `GetFileInformationByHandle`.
fn single_name(file: &File, opened: &Metadata) -> Result<bool, CutError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let _ = file;
        Ok(opened.nlink() == 1)
    }
    #[cfg(windows)]
    {
        let _ = opened;
        Ok(crate::reparse::handle_identity(file)?.2 == 1)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (file, opened);
        Ok(true)
    }
}

/// Check the literal journal leaf before opening it, and keep recovery tied to
/// the same file that was parsed. A project-supplied symlink must never turn a
/// crash-tail repair into a write to an unrelated local file.
pub(crate) fn open_plain_journal(
    path: &Path,
    write: bool,
    append: bool,
    expected: Option<&Metadata>,
) -> Result<File, CutError> {
    let leaf = std::fs::symlink_metadata(path)?;
    // Only a name-surrogate reparse point (symbolic link, junction) names
    // another entry; cloud placeholders and other reparse points do not.
    let reparse = crate::reparse::names_another_entry(&leaf);
    if !leaf.file_type().is_file() || leaf.file_type().is_symlink() || reparse {
        return Err(CutError::new(
            codes::INVALID_ARGS,
            "Project history is not a regular file",
            format!("{} is a link or is not a file", path.display()),
        )
        .with_suggested_action("Restore the project history as a regular file from a trusted project copy, then open the project again."));
    }
    let mut options = OpenOptions::new();
    options.read(true).write(write).append(append);
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use std::os::unix::fs::OpenOptionsExt;
        #[cfg(target_os = "linux")]
        const O_NOFOLLOW: i32 = 0o400000;
        #[cfg(target_os = "macos")]
        const O_NOFOLLOW: i32 = 0x100;
        options.custom_flags(O_NOFOLLOW);
    }
    let file = options.open(path)?;
    let opened = file.metadata()?;
    // A second name (hard link) would make every append, and the tail repair's
    // truncation, write into a file outside the project (item 140 sweep).
    if !single_name(&file, &opened)? {
        return Err(CutError::new(
            codes::INVALID_ARGS,
            "operation journal is shared with another file",
            format!(
                "{} is a second name (hard link) of a file elsewhere, so Cut does not write to it",
                path.display()
            ),
        )
        .with_suggested_action(
            "copy the project folder to a new place (a copy has its own files) and open the copy",
        ));
    }
    if !opened.is_file()
        || !same_file(&leaf, &opened)
        || expected.is_some_and(|original| !same_file(original, &opened))
    {
        return Err(CutError::new(
            codes::CONFLICT,
            "Project history changed while opening",
            format!(
                "the file at {} changed while it was being opened",
                path.display()
            ),
        )
        .with_suggested_action("Close other copies of this project, then open it again."));
    }
    Ok(file)
}

fn unique_recovery_names(path: &Path) -> (String, String) {
    let base = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("ops.jsonl");
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let stem = format!("{base}.recovery-{}-{nonce}", std::process::id());
    (format!("{stem}.tail"), format!("{stem}.json"))
}

fn recover_tail(
    path: &Path,
    journal_file: &File,
    bytes: &[u8],
    start: usize,
    cause: &str,
) -> Result<JournalRecovery, CutError> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let (quarantine_file, note_file) = unique_recovery_names(path);
    let quarantine_path = parent.join(&quarantine_file);
    let note_path = parent.join(&note_file);

    let mut quarantine = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&quarantine_path)?;
    quarantine.write_all(&bytes[start..])?;
    quarantine.sync_all()?;

    let journal = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("ops.jsonl");
    let note = RecoveryNote {
        schema: "shellx-cut/journal-recovery/1",
        journal,
        discarded_start: start as u64,
        discarded_end: bytes.len() as u64,
        quarantine_file: &quarantine_file,
        cause,
    };
    let mut note_out = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&note_path)?;
    note_out.write_all(serde_json::to_string_pretty(&note)?.as_bytes())?;
    note_out.write_all(b"\n")?;
    note_out.sync_all()?;

    journal_file.set_len(start as u64)?;
    journal_file.sync_all()?;
    sync_parent(path);

    Ok(JournalRecovery {
        discarded_start: start as u64,
        discarded_end: bytes.len() as u64,
        quarantine_file,
        note_file,
    })
}

fn next_sequence(records: &[OpRecord]) -> u64 {
    records
        .iter()
        .filter_map(|record| record.op_id.strip_prefix("op_")?.parse::<u64>().ok())
        .max()
        .unwrap_or(records.len() as u64)
}

pub(crate) fn open_and_recover(path: &Path) -> Result<JournalScan, CutError> {
    let mut read_file = open_plain_journal(path, false, false, None)?;
    let original = read_file.metadata()?;
    if original.len() > MAX_JOURNAL_BYTES {
        return Err(journal_size_error(original.len(), MAX_JOURNAL_BYTES));
    }
    let mut bytes = Vec::new();
    (&mut read_file)
        .take(MAX_JOURNAL_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_JOURNAL_BYTES {
        return Err(journal_size_error(bytes.len() as u64, MAX_JOURNAL_BYTES));
    }
    if read_file.metadata()?.len() != bytes.len() as u64 {
        return Err(CutError::new(
            codes::CONFLICT,
            "Project history changed while opening",
            format!(
                "the file at {} changed size while it was being opened",
                path.display()
            ),
        )
        .with_suggested_action("Close other copies of this project, then open it again."));
    }
    let parsed = parse(&bytes)?;
    if parsed.torn_tail.is_none() && !bytes.is_empty() && bytes.last() != Some(&b'\n') {
        ensure_newline_room(bytes.len() as u64, MAX_JOURNAL_BYTES)?;
    }
    // Acquire the write handle before creating recovery evidence. If the
    // journal changed after the read, fail without creating sidecars or editing.
    let mut write_file =
        if parsed.torn_tail.is_some() || (!bytes.is_empty() && bytes.last() != Some(&b'\n')) {
            let file = open_plain_journal(path, true, false, Some(&original))?;
            if file.metadata()?.len() != bytes.len() as u64 {
                return Err(CutError::new(
                    codes::CONFLICT,
                    "Project history changed during recovery",
                    format!(
                        "the file at {} changed size during recovery",
                        path.display()
                    ),
                )
                .with_suggested_action("Close other copies of this project, then open it again."));
            }
            Some(file)
        } else {
            None
        };
    let recovery = match parsed.torn_tail {
        Some((start, cause)) => Some(recover_tail(
            path,
            write_file
                .as_ref()
                .expect("recovery has a checked write handle"),
            &bytes,
            start,
            &cause,
        )?),
        None => None,
    };
    let byte_len = recovery
        .as_ref()
        .map_or(bytes.len() as u64, |recovery| recovery.discarded_start);

    // A complete final JSON record without its newline is valid, but appending
    // directly after it would concatenate two objects. Canonicalize that
    // boundary once at open.
    if recovery.is_none() && byte_len > 0 && bytes.last() != Some(&b'\n') {
        let file = write_file
            .as_mut()
            .expect("newline has a checked write handle");
        use std::io::{Seek, SeekFrom};
        file.seek(SeekFrom::End(0))?;
        file.write_all(b"\n")?;
        file.sync_all()?;
    }

    let requests = RequestIndex::from_records(&parsed.records)?;
    Ok(JournalScan {
        next_seq: next_sequence(&parsed.records),
        recovery,
        requests,
        records: parsed.records,
    })
}

#[cfg(test)]
mod tests;
