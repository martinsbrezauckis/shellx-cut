use super::*;

#[test]
fn only_a_window_this_engine_wrote_and_left_unchanged_is_trusted() {
    let dir = tempfile::tempdir().unwrap();
    let seg = dir.path().join("seg_0123456789abcdef.mp4");
    std::fs::write(&seg, b"planted by the sender").unwrap();
    assert!(!trusted(&seg), "a file nobody recorded is not reused");
    std::fs::write(&seg, b"encoded here").unwrap();
    remember(&seg);
    assert!(trusted(&seg));
    std::fs::write(&seg, b"changed afterwards").unwrap();
    assert!(!trusted(&seg), "a changed window is encoded again");
    assert!(!trusted(&dir.path().join("missing.mp4")));
}

#[test]
fn checked_bytes_count_only_when_they_are_what_this_engine_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let report = dir.path().join("a1.perception.json");
    std::fs::write(&report, b"made here").unwrap();
    remember(&report);
    assert!(trusted_bytes(&report, b"made here"));
    assert!(!trusted_bytes(&report, b"other bytes"));
    assert!(!trusted_bytes(
        &dir.path().join("missing.json"),
        b"made here"
    ));
}

#[test]
fn a_hash_the_caller_computed_is_trusted_only_as_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let part = dir.path().join("part.mp4");
    std::fs::write(&part, b"made here").unwrap();
    let hash = content_hash(&part, u64::MAX).unwrap();
    assert!(!trusted_hash(&part, &hash), "nothing recorded yet");
    remember_hash(&part, &hash);
    assert!(trusted_hash(&part, &hash));
    assert!(trusted(&part), "the same record serves both checks");
    assert!(
        !trusted_hash(&part, "0000"),
        "another content is not this record"
    );
    assert!(!trusted_hash(&part, ""), "an empty hash proves nothing");
}

#[test]
fn a_source_record_counts_only_for_the_unchanged_file_and_its_binding() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("clip.mp4");
    std::fs::write(&source, b"source").unwrap();
    assert!(!source_unchanged_for(&source, "probe one"));
    remember_source(&source, "probe one");
    assert!(source_unchanged_for(&source, "probe one"));
    assert!(!source_unchanged_for(&source, "probe two"), "another probe");
    std::fs::write(&source, b"a longer source").unwrap();
    assert!(
        !source_unchanged_for(&source, "probe one"),
        "a changed file"
    );
    assert!(!trusted(&source), "not a derived-file record");
}

#[test]
fn a_bound_record_counts_only_for_what_the_file_was_made_for() {
    let dir = tempfile::tempdir().unwrap();
    let proxy = dir.path().join("b1.mp4");
    std::fs::write(&proxy, b"made for b1").unwrap();
    remember_bound(&proxy, "proxy b1 sha256:bb");
    assert!(trusted_bound(&proxy, "proxy b1 sha256:bb"));
    let before = HASH_READS.with(|n| n.get());
    assert!(
        !trusted_bound(&proxy, "proxy a1 sha256:aa"),
        "made for another asset"
    );
    assert_eq!(HASH_READS.with(|n| n.get()), before);
    assert!(trusted(&proxy), "still this engine's own file");
    assert!(
        trusted_bytes(&proxy, b"made for b1"),
        "a bound record still answers for bytes already read"
    );
    assert!(trusted_hash(
        &proxy,
        &content_hash(&proxy, u64::MAX).unwrap()
    ));
    remember(&proxy);
    assert!(
        !trusted_bound(&proxy, "proxy b1 sha256:bb"),
        "an unbound record binds nothing"
    );
    #[cfg(unix)]
    {
        // A link at another asset's name resolves to b1's file and record.
        remember_bound(&proxy, "proxy b1 sha256:bb");
        let link = dir.path().join("a1.mp4");
        std::os::unix::fs::symlink(&proxy, &link).unwrap();
        assert!(!trusted_bound(&link, "proxy a1 sha256:aa"));
    }
}

#[test]
fn paused_source_status_needs_metadata_in_the_matching_producer_record() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.mp4");
    std::fs::write(&source, b"saved take").unwrap();
    let hash = content_hash(&source, u64::MAX).unwrap();
    assert!(remember_paused_source_hash(
        &source,
        "pause facts",
        &hash,
        None
    ));
    assert!(!paused_source_stat_matches(&source, "pause facts"));
    assert!(trusted_bound(&source, "pause facts"));

    assert!(remember_paused_source_hash(
        &source,
        "pause facts",
        &hash,
        Some(&std::fs::metadata(&source).unwrap()),
    ));
    let before = HASH_READS.with(|n| n.get());
    assert!(paused_source_stat_matches(&source, "pause facts"));
    assert!(!paused_source_stat_matches(&source, "other facts"));
    assert_eq!(HASH_READS.with(|n| n.get()), before);

    remember(&source);
    assert!(paused_source_origin_recorded(&source));
    assert!(!paused_source_stat_matches(&source, "pause facts"));
}

#[test]
fn a_file_without_an_engine_record_is_never_read() {
    let dir = tempfile::tempdir().unwrap();
    let planted = dir.path().join("sha256_planted_v.mp4");
    std::fs::write(&planted, vec![7u8; 4 << 20]).unwrap();
    let before = HASH_READS.with(|n| n.get());
    assert!(!trusted(&planted));
    assert_eq!(
        HASH_READS.with(|n| n.get()),
        before,
        "no record means no content read"
    );
}

#[test]
fn a_recorded_file_above_the_size_bound_is_not_read_and_not_trusted() {
    let dir = tempfile::tempdir().unwrap();
    let big = dir.path().join("sha256_big_v.mp4");
    std::fs::write(&big, vec![1u8; 4096]).unwrap();
    remember(&big);
    assert!(trusted_up_to(&big, 4096), "at the bound it is checked");
    let before = HASH_READS.with(|n| n.get());
    assert!(!trusted_up_to(&big, 4095));
    assert_eq!(
        HASH_READS.with(|n| n.get()),
        before,
        "over the bound: no read"
    );
}
