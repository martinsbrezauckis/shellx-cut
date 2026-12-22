use super::*;

fn img(id_seed: &str, name: &str, added: u64) -> LibItem {
    LibItem {
        id: id_seed.to_string(),
        kind: "image".into(),
        name: name.into(),
        src_path: Some(format!("/m/{name}")),
        blob: None,
        tags: vec![],
        folder: None,
        favorite: false,
        added_ms: added,
        used_ms: None,
        uses: None,
        source: "user".into(),
        probe: None,
    }
}

#[test]
fn upsert_dedups_by_id_and_preserves_added() {
    let mut m = LibraryManifest::default();
    m.upsert(img("a", "one.png", 100));
    let mut again = img("a", "one-renamed.png", 999);
    again.tags = vec!["k".into()];
    m.upsert(again);
    assert_eq!(m.items.len(), 1);
    assert_eq!(m.items[0].name, "one-renamed.png");
    assert_eq!(m.items[0].added_ms, 100); // immutable
    assert_eq!(m.items[0].tags, vec!["k".to_string()]);
}

#[test]
fn remove_returns_item_and_blob_guard() {
    let mut m = LibraryManifest::default();
    let mut b = img("a", "x.png", 1);
    b.src_path = None;
    b.blob = Some("hash.png".into());
    m.upsert(b);
    m.upsert({
        let mut c = img("b", "y.png", 1);
        c.src_path = None;
        c.blob = Some("hash.png".into()); // shares the blob
        c
    });
    assert!(m.blob_referenced("hash.png"));
    let removed = m.remove("a").unwrap();
    assert_eq!(removed.blob.as_deref(), Some("hash.png"));
    assert!(m.blob_referenced("hash.png")); // 'b' still references → don't unlink
    m.remove("b");
    assert!(!m.blob_referenced("hash.png")); // now safe to unlink
}

#[test]
fn move_tag_favorite_use() {
    let mut m = LibraryManifest::default();
    m.upsert(img("a", "x.png", 1));
    assert!(m.move_to("a", Some("Logos".into())));
    assert_eq!(m.items[0].folder.as_deref(), Some("Logos"));
    assert!(m.move_to("a", Some("".into()))); // empty clears
    assert_eq!(m.items[0].folder, None);
    assert!(m.set_tags("a", vec!["brand".into(), "blue".into()]));
    assert_eq!(m.items[0].tags.len(), 2);
    assert!(m.set_favorite("a", true));
    assert!(m.items[0].favorite);
    assert!(m.bump_use("a", 500));
    assert!(m.bump_use("a", 600));
    assert_eq!(m.items[0].uses, Some(2));
    assert_eq!(m.items[0].used_ms, Some(600));
    assert!(!m.bump_use("missing", 1));
}

#[test]
fn folders_add_rename_remove_repoint() {
    let mut m = LibraryManifest::default();
    assert!(m.add_folder("A"));
    assert!(!m.add_folder("A")); // dup
    assert!(!m.add_folder("  ")); // empty
    m.upsert({
        let mut i = img("x", "x.png", 1);
        i.folder = Some("A".into());
        i
    });
    assert!(m.rename_folder("A", "B"));
    assert_eq!(m.items[0].folder.as_deref(), Some("B"));
    assert!(!m.rename_folder("nope", "C"));
    assert!(m.remove_folder("B"));
    assert_eq!(m.items[0].folder, None); // un-foldered, not deleted
    assert!(m.items.len() == 1);
}

#[test]
fn query_filters_and_sorts() {
    let mut m = LibraryManifest::default();
    let mut a = img("a", "Alpha", 10);
    a.kind = "video".into();
    a.tags = vec!["hero".into()];
    let mut b = img("b", "Beta", 30);
    b.folder = Some("F".into());
    let c = img("c", "Gamma", 20);
    m.upsert(a);
    m.upsert(b);
    m.upsert(c);
    m.bump_use("c", 999);
    // added (default) = newest first
    assert_eq!(m.query(None, None, None, None, "added")[0].name, "Beta");
    // name asc
    assert_eq!(m.query(None, None, None, None, "name")[0].name, "Alpha");
    // recent = used desc → Gamma (used) first
    assert_eq!(m.query(None, None, None, None, "recent")[0].name, "Gamma");
    // kind filter
    let vids = m.query(Some("video"), None, None, None, "added");
    assert_eq!(vids.len(), 1);
    assert_eq!(vids[0].name, "Alpha");
    // folder filter
    assert_eq!(m.query(None, Some("F"), None, None, "added").len(), 1);
    // tag filter
    assert_eq!(m.query(None, None, Some("hero"), None, "added").len(), 1);
    // name search
    assert_eq!(m.query(None, None, None, Some("amm"), "added").len(), 1);
    // free-text search also matches a TAG substring (Alpha is tagged "hero"):
    // "her" is in no NAME, so a name-only filter would return 0.
    let by_tag = m.query(None, None, None, Some("her"), "added");
    assert_eq!(by_tag.len(), 1);
    assert_eq!(by_tag[0].name, "Alpha");
    let beta = m.items.iter_mut().find(|item| item.id == "b").unwrap();
    beta.tags = vec!["Hero".into(), "secondary".into()];
    assert_eq!(
        m.tag_facets(),
        vec!["hero".to_string(), "secondary".to_string()]
    );
    // The single tag chip must find both spellings, but never a substring.
    for tag in ["hero", "Hero", "HERO"] {
        assert_eq!(m.query(None, None, Some(tag), None, "added").len(), 2);
    }
    assert!(m.query(None, None, Some("her"), None, "added").is_empty());
}

#[test]
fn query_refs_filters_favorites_and_exact_ids_before_paging() {
    let mut m = LibraryManifest::default();
    for n in 0..1_000_u64 {
        let mut item = img(&format!("id-{n:04}"), &format!("asset-{n:04}.png"), n);
        item.favorite = n % 10 == 0;
        m.upsert(item);
    }

    let favorites = m.query_refs(None, None, None, None, true, None, "added");
    assert_eq!(favorites.len(), 100);
    assert_eq!(favorites[0].id, "id-0990");

    let wanted = HashSet::from([
        "id-0001".to_string(),
        "id-0501".to_string(),
        "id-0999".to_string(),
    ]);
    let exact = m.query_refs(None, None, None, None, false, Some(&wanted), "added");
    assert_eq!(
        exact
            .iter()
            .map(|item| item.id.as_str())
            .collect::<Vec<_>>(),
        vec!["id-0999", "id-0501", "id-0001"]
    );
}

#[test]
fn relink_preserves_identity_and_organization_and_rejects_wrong_media() {
    let mut m = LibraryManifest::default();
    let mut item = img("same-id", "Original name.png", 42);
    item.tags = vec!["hero".into()];
    item.folder = Some("Campaign".into());
    item.favorite = true;
    item.uses = Some(7);
    m.upsert(item);
    let replacement_probe = LibProbe {
        width: Some(1920),
        height: Some(1080),
        ..LibProbe::default()
    };

    let conflict = m
        .relink(
            "same-id",
            "/new/different.png".into(),
            "different-id",
            "image",
            replacement_probe.clone(),
        )
        .unwrap_err();
    assert_eq!(conflict.code, cut_core::error_codes::CONFLICT);
    assert_eq!(m.items[0].src_path.as_deref(), Some("/m/Original name.png"));

    let repaired = m
        .relink(
            "same-id",
            "/new/original.png".into(),
            "same-id",
            "image",
            replacement_probe.clone(),
        )
        .unwrap();
    assert_eq!(repaired.src_path.as_deref(), Some("/new/original.png"));
    assert_eq!(repaired.name, "Original name.png");
    assert_eq!(repaired.tags, vec!["hero".to_string()]);
    assert_eq!(repaired.folder.as_deref(), Some("Campaign"));
    assert!(repaired.favorite);
    assert_eq!(repaired.uses, Some(7));
    assert_eq!(repaired.probe, Some(replacement_probe));
}

#[test]
fn relink_refuses_managed_copies() {
    let mut m = LibraryManifest::default();
    let mut item = img("managed", "managed.png", 1);
    item.src_path = None;
    item.blob = Some("managed.png".into());
    m.upsert(item);
    let error = m
        .relink(
            "managed",
            "/replacement.png".into(),
            "managed",
            "image",
            LibProbe::default(),
        )
        .unwrap_err();
    assert_eq!(error.code, cut_core::error_codes::INVALID_ARGS);
}

#[test]
fn page_bounds_handles_empty_boundary_and_large_fixtures() {
    assert_eq!(page_bounds(0, 0, 100), (0, 0, None));
    assert_eq!(page_bounds(20, 0, 100), (0, 20, None));
    assert_eq!(page_bounds(1_000, 0, 100), (0, 100, Some(100)));
    assert_eq!(page_bounds(1_000, 900, 100), (900, 1_000, None));
    assert_eq!(page_bounds(10_000, 9_900, 100), (9_900, 10_000, None));
    assert_eq!(page_bounds(10_000, 20_000, 100), (10_000, 10_000, None));
}

#[test]
fn media_path_requires_a_real_file_for_links_and_managed_copies() {
    let dir = tempfile::tempdir().unwrap();
    let linked_path = dir.path().join("linked.mp4");
    let blob_path = dir.path().join("managed.mp4");
    std::fs::write(&linked_path, b"linked").unwrap();
    std::fs::write(&blob_path, b"managed").unwrap();

    let mut linked = img("linked", "linked.mp4", 1);
    linked.src_path = Some(linked_path.to_string_lossy().into_owned());
    let mut managed = img("managed", "managed.mp4", 2);
    managed.src_path = None;
    managed.blob = Some("managed.mp4".into());

    assert_eq!(
        item_media_path_from_item(&linked, Some(dir.path())),
        Some(linked_path.clone())
    );
    assert_eq!(
        item_media_path_from_item(&managed, Some(dir.path())),
        Some(blob_path.clone())
    );

    std::fs::remove_file(linked_path).unwrap();
    std::fs::remove_file(blob_path).unwrap();
    assert_eq!(item_media_path_from_item(&linked, Some(dir.path())), None);
    assert_eq!(item_media_path_from_item(&managed, Some(dir.path())), None);
}

#[test]
fn id_from_hash_strips_prefix_and_truncates() {
    let id = id_from_hash("sha256:0123456789abcdef0123456789abcdef");
    assert_eq!(id, "0123456789abcdef");
    assert_eq!(id_from_hash("deadbeef").len(), 8);
}

#[test]
fn blob_paths_reject_traversal_and_absolute_names() {
    assert!(!is_safe_blob_filename("../outside.mp4"));
    assert!(!is_safe_blob_filename("nested/blob.mp4"));
    assert!(!is_safe_blob_filename("C:\\outside.mp4"));
    assert!(!is_safe_blob_filename("/outside.mp4"));
    assert!(is_safe_blob_filename("0123456789abcdef.mp4"));
}

#[test]
fn item_media_path_rejects_untrusted_blob_paths() {
    let dir = tempfile::tempdir().unwrap();
    let outside = dir.path().join("outside.mp4");
    std::fs::write(&outside, b"outside").unwrap();
    let mut item = img("asset", "outside.mp4", 1);
    item.src_path = None;
    item.blob = Some("../outside.mp4".into());

    assert_eq!(
        item_media_path_from_item(&item, Some(dir.path())),
        None,
        "restored blob names must stay inside the library blob root"
    );
}

#[test]
fn blob_filename_requires_an_exact_sha256() {
    let error = blob_filename("sha256:short", "mp4").unwrap_err();
    assert_eq!(
        error.suggested_action.as_deref(),
        Some("Re-import the media so Cut can identify its contents.")
    );
    assert!(blob_filename(&format!("sha256:{}", "a".repeat(64)), "mp4").is_ok());
}

#[test]
fn verified_content_hash_rejects_forged_exact_hashes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("asset.bin");
    std::fs::write(&path, b"real bytes").unwrap();
    let forged = format!("sha256:{}", "a".repeat(64));

    assert!(verified_content_hash(&path, Some(forged)).is_err());
    assert!(verified_content_hash(&path, Some("legacy-hash".into())).is_err());
}

#[test]
fn verified_content_hash_rejects_forged_sampled_hashes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("asset.bin");
    std::fs::write(&path, b"real bytes").unwrap();
    let forged = format!("sha256s:{}", "a".repeat(64));
    assert!(verified_content_hash(&path, Some(forged)).is_err());
}
