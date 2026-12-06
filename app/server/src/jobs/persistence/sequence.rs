//! Job sequence numbers taken from record names and ids.

/// Highest job sequence number taken from a name: a planted
/// `job_18446744073709551615.json` must not wrap the counter.
const MAX_JOB_SEQUENCE: u64 = 1_000_000_000_000;

pub(super) fn sequence_from_filename(filename: &str) -> Option<u64> {
    filename
        .strip_suffix(".json")
        .and_then(sequence_from_job_id)
}

pub(super) fn sequence_from_job_id(job_id: &str) -> Option<u64> {
    let suffix = job_id.strip_prefix("job_")?;
    (!suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit()))
        .then(|| suffix.parse().ok())
        .flatten()
        .filter(|sequence| *sequence <= MAX_JOB_SEQUENCE)
}
