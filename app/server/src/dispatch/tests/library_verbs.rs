//! The Library organization verbs through the real dispatcher, against a real
//! manifest file in an isolated state folder (no media probe, no ffmpeg).
use super::private_home::run_with_private_home;
use super::*;
use crate::library::{LibItem, LibraryManifest};

fn item(id: &str) -> LibItem {
    LibItem {
        id: id.into(),
        kind: "video".into(),
        name: format!("{id}.mp4"),
        src_path: Some(format!("/media/{id}.mp4")),
        blob: None,
        tags: vec![],
        folder: None,
        favorite: false,
        added_ms: 1_000,
        used_ms: None,
        uses: None,
        source: "user".into(),
        probe: None,
    }
}

fn seed(items: &[&str], folders: &[&str]) {
    crate::library::mutate_manifest(|manifest| {
        *manifest = LibraryManifest::default();
        for id in items {
            manifest.upsert(item(id));
        }
        manifest.folders = folders.iter().map(|folder| (*folder).to_owned()).collect();
        Ok(())
    })
    .unwrap();
}

fn stored(id: &str) -> Option<LibItem> {
    crate::library::with_manifest(|manifest| manifest.items.iter().find(|i| i.id == id).cloned())
        .unwrap()
}

async fn call(state: &AppState, verb: &str, args: Value) -> VerbResult {
    dispatch(state, verb, args, test_actor()).await
}

#[tokio::test]
async fn library_tag_favorite_move_and_use_change_only_the_named_item() {
    if run_with_private_home("dispatch::tests::library_verbs::library_tag_favorite_move_and_use_change_only_the_named_item") {
        return;
    }
    seed(&["aaa", "bbb"], &["Interviews"]);
    let state = AppState::new();

    let tagged = call(
        &state,
        "library.tag",
        json!({"id":"aaa","tags":["b-roll","city"]}),
    )
    .await;
    assert!(tagged.ok, "{:?}", tagged.error);
    assert_eq!(
        tagged.result.unwrap()["item"]["tags"],
        json!(["b-roll", "city"])
    );
    assert_eq!(stored("aaa").unwrap().tags, ["b-roll", "city"]);
    assert!(stored("bbb").unwrap().tags.is_empty());
    // A second call replaces the whole tag set.
    assert!(
        call(&state, "library.tag", json!({"id":"aaa","tags":[]}))
            .await
            .ok
    );
    assert!(stored("aaa").unwrap().tags.is_empty());

    let pinned = call(&state, "library.favorite", json!({"id":"aaa","on":true})).await;
    assert_eq!(pinned.result.unwrap()["item"]["favorite"], true);
    assert!(stored("aaa").unwrap().favorite && !stored("bbb").unwrap().favorite);
    assert!(
        call(&state, "library.favorite", json!({"id":"aaa","on":false}))
            .await
            .ok
    );
    assert!(!stored("aaa").unwrap().favorite);

    let moved = call(
        &state,
        "library.move",
        json!({"id":"aaa","folder":"Interviews"}),
    )
    .await;
    assert_eq!(moved.result.unwrap()["item"]["folder"], "Interviews");
    assert_eq!(stored("aaa").unwrap().folder.as_deref(), Some("Interviews"));
    // No folder (or an empty one) puts it back at the root.
    assert!(call(&state, "library.move", json!({"id":"aaa"})).await.ok);
    assert_eq!(stored("aaa").unwrap().folder, None);

    for expected in [1u64, 2] {
        let used = call(&state, "library.use", json!({"id":"aaa"})).await;
        assert!(used.ok, "{:?}", used.error);
        assert_eq!(used.result.unwrap()["item"]["uses"], expected);
    }
    assert!(stored("aaa").unwrap().used_ms.is_some());
    assert_eq!(
        stored("bbb").unwrap().uses,
        None,
        "the other item is untouched"
    );
}

#[tokio::test]
async fn library_item_verbs_refuse_an_unknown_id_and_say_how_to_find_one() {
    if run_with_private_home("dispatch::tests::library_verbs::library_item_verbs_refuse_an_unknown_id_and_say_how_to_find_one") {
        return;
    }
    seed(&["aaa"], &[]);
    let state = AppState::new();
    for (verb, args) in [
        ("library.tag", json!({"id":"nope","tags":["x"]})),
        ("library.favorite", json!({"id":"nope","on":true})),
        ("library.move", json!({"id":"nope","folder":"F"})),
        ("library.use", json!({"id":"nope"})),
    ] {
        let refused = call(&state, verb, args).await;
        assert!(!refused.ok, "{verb}");
        let error = refused.error.unwrap();
        assert_eq!(error.code, error_codes::NOT_FOUND, "{verb}: {error:?}");
        assert!(error.message.contains("nope"), "{verb}: {error:?}");
        assert!(
            error.cause.contains("absent from the current library"),
            "{verb}: {error:?}"
        );
        assert!(
            error
                .suggested_action
                .as_deref()
                .unwrap()
                .contains("library.list"),
            "{verb}: {error:?}"
        );
    }
    assert_eq!(
        stored("aaa").unwrap(),
        item("aaa"),
        "a refusal changes nothing"
    );
}

#[tokio::test]
async fn library_folder_rename_and_remove_follow_their_items() {
    if run_with_private_home(
        "dispatch::tests::library_verbs::library_folder_rename_and_remove_follow_their_items",
    ) {
        return;
    }
    seed(&["aaa", "bbb"], &["Old", "Other"]);
    let state = AppState::new();
    assert!(
        call(&state, "library.move", json!({"id":"aaa","folder":"Old"}))
            .await
            .ok
    );

    let renamed = call(
        &state,
        "library.folder_rename",
        json!({"old":"Old","new":"New"}),
    )
    .await;
    assert!(renamed.ok, "{:?}", renamed.error);
    let renamed = renamed.result.unwrap();
    assert_eq!(renamed["renamed"], true);
    assert_eq!(renamed["folders"], json!(["New", "Other"]));
    assert_eq!(stored("aaa").unwrap().folder.as_deref(), Some("New"));

    // An unknown folder or a name that is taken renames nothing.
    for (old, new) in [("Missing", "X"), ("New", "Other"), ("New", "  ")] {
        let result = call(
            &state,
            "library.folder_rename",
            json!({"old":old,"new":new}),
        )
        .await;
        assert_eq!(result.result.unwrap()["renamed"], false, "{old} -> {new}");
    }
    assert_eq!(stored("aaa").unwrap().folder.as_deref(), Some("New"));

    let removed = call(&state, "library.folder_remove", json!({"name":"New"})).await;
    let removed = removed.result.unwrap();
    assert_eq!(removed["removed"], true);
    assert_eq!(removed["folders"], json!(["Other"]));
    assert_eq!(
        stored("aaa").unwrap().folder,
        None,
        "its items go to the root, they are not deleted"
    );
    let again = call(&state, "library.folder_remove", json!({"name":"New"})).await;
    assert_eq!(again.result.unwrap()["removed"], false);
}

#[tokio::test]
async fn library_remove_drops_the_item_and_a_second_call_removes_nothing() {
    if run_with_private_home("dispatch::tests::library_verbs::library_remove_drops_the_item_and_a_second_call_removes_nothing") {
        return;
    }
    seed(&["aaa", "bbb"], &[]);
    let state = AppState::new();

    let first = call(&state, "library.remove", json!({"id":"aaa"})).await;
    assert!(first.ok, "{:?}", first.error);
    assert_eq!(first.result.unwrap()["removed"], true);
    assert!(stored("aaa").is_none());
    assert!(stored("bbb").is_some(), "only the named item goes");

    let second = call(&state, "library.remove", json!({"id":"aaa"})).await;
    assert!(second.ok, "removing an unknown id is not an error");
    assert_eq!(second.result.unwrap()["removed"], false);

    let missing = call(&state, "library.remove", json!({})).await;
    assert_eq!(missing.error.unwrap().code, error_codes::INVALID_ARGS);
}

#[test]
fn project_list_home_stays_stable_during_isolated_library_test() {
    let original = crate::userdata::projects_index_path().unwrap();
    std::thread::scope(|scope| {
        let child = scope.spawn(|| {
            let ran = run_with_private_home(
                "dispatch::tests::library_verbs::library_tag_favorite_move_and_use_change_only_the_named_item",
            );
            assert!(ran);
        });
        let mut checks = 0;
        while checks < 500 || !child.is_finished() {
            assert_eq!(
                crate::userdata::projects_index_path().unwrap(),
                original,
                "another test's project list was redirected"
            );
            checks += 1;
            std::thread::yield_now();
        }
        child.join().unwrap();
    });
}
