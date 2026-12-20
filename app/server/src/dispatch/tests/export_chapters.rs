//! Default-output chapter serialization regression.

use super::*;

/// export.chapters: markers → a time-sorted "M:SS Label" chapter file.
#[test]
fn export_chapters_writes_sorted_chapter_list() {
    let _output_fixture = crate::output_paths::test_fixture::SessionOutputDirFixture::new();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new();
        dispatch(
            &state,
            "project.create",
            json!({"name":"t","dir": dir.path().join("t.cutproj")}),
            test_actor(),
        )
        .await;
        // add out of order — export must time-sort.
        dispatch(
            &state,
            "edit.add_marker",
            json!({"at_ms": 65000, "label": "Part 2"}),
            test_actor(),
        )
        .await;
        dispatch(
            &state,
            "edit.add_marker",
            json!({"at_ms": 0, "label": "Intro"}),
            test_actor(),
        )
        .await;
        let r = dispatch(&state, "export.chapters", json!({}), test_actor()).await;
        assert!(r.ok, "{:?}", r.error);
        let res = r.result.unwrap();
        assert_eq!(res["chapter_count"], 2);
        assert_eq!(res["first_at_zero"], true);
        let content = std::fs::read_to_string(res["path"].as_str().unwrap()).unwrap();
        assert_eq!(
            content, "0:00 Intro\n1:05 Part 2\n",
            "sorted, M:SS formatted"
        );
    });
}

#[test]
fn export_chapters_isolates_projects_and_rejects_empty_markers() {
    let _output_fixture = crate::output_paths::test_fixture::SessionOutputDirFixture::new();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let first = AppState::new();
        let second = AppState::new();
        for (state, name) in [(&first, "first"), (&second, "second")] {
            let created = dispatch(
                state,
                "project.create",
                json!({"name": name, "dir": dir.path().join(format!("{name}.cutproj"))}),
                test_actor(),
            )
            .await;
            assert!(created.ok, "{:?}", created.error);
            let empty = dispatch(state, "export.chapters", json!({}), test_actor()).await;
            assert!(!empty.ok);
            let added = dispatch(
                state,
                "edit.add_marker",
                json!({"at_ms": 0, "label": format!("{name}\n9:99 EVIL")}),
                test_actor(),
            )
            .await;
            assert!(added.ok, "{:?}", added.error);
        }
        for (state, name) in [(&second, "second"), (&first, "first")] {
            let exported = dispatch(state, "export.chapters", json!({}), test_actor()).await;
            assert!(exported.ok, "{:?}", exported.error);
            let result = exported.result.unwrap();
            let body = std::fs::read_to_string(result["path"].as_str().unwrap()).unwrap();
            assert_eq!(body, format!("0:00 {name}9:99 EVIL\n"));
        }
    });
}

#[test]
fn export_chapters_keeps_control_bearing_labels_on_one_line() {
    let _output_fixture = crate::output_paths::test_fixture::SessionOutputDirFixture::new();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new();
        let created = dispatch(
            &state,
            "project.create",
            json!({"name":"t","dir": dir.path().join("t.cutproj")}),
            test_actor(),
        )
        .await;
        assert!(created.ok, "{:?}", created.error);
        let labels = [
            "Intro\n9:99 EVIL",
            "Part\r9:99 EVIL",
            "é\u{1f}\u{7f}\u{85}\u{9f}nd",
        ];
        for (at_ms, label) in [0, 60_000, 3_600_000].into_iter().zip(labels) {
            let added = dispatch(
                &state,
                "edit.add_marker",
                json!({"at_ms": at_ms, "label": label}),
                test_actor(),
            )
            .await;
            assert!(added.ok, "{:?}", added.error);
        }
        let r = dispatch(&state, "export.chapters", json!({}), test_actor()).await;
        assert!(r.ok, "{:?}", r.error);
        let res = r.result.unwrap();
        assert_eq!(res["chapter_count"], 3);
        let content = std::fs::read_to_string(res["path"].as_str().unwrap()).unwrap();
        let lines: Vec<_> = content
            .split(['\r', '\n'])
            .filter(|s| !s.is_empty())
            .collect();
        assert_eq!(lines.len(), 3, "{content:?}");
        assert!(!lines.iter().any(|line| line.starts_with("9:99 EVIL")));
        assert_eq!(
            content,
            "0:00 Intro9:99 EVIL\n1:00 Part9:99 EVIL\n1:00:00 énd\n"
        );
        let project = state.project.read().await;
        let markers = &project.as_ref().unwrap().project.markers;
        assert_eq!(
            markers.iter().map(|m| m.label.as_str()).collect::<Vec<_>>(),
            labels
        );
    });
}

#[tokio::test]
async fn empty_ass_export_preserves_an_existing_file_for_plain_and_karaoke() {
    let _output_fixture = crate::output_paths::test_fixture::SessionOutputDirFixture::new();
    let root = tempfile::tempdir().unwrap();
    let state = AppState::new();
    let created = dispatch(
        &state,
        "project.create",
        json!({"name":"empty-ass", "dir": root.path().join("empty-ass.cutproj")}),
        test_actor(),
    )
    .await;
    assert!(created.ok, "project creation failed: {:?}", created.error);
    let origin = created.result.as_ref().unwrap()["project"]["project_identity"]
        ["origin_path_sha256"]
        .as_str()
        .expect("authorized project origin")
        .to_string();
    let project_dir = state.project.read().await.as_ref().unwrap().dir.clone();
    let output = project_dir.join("exports").join("captions.ass");
    std::fs::create_dir_all(output.parent().unwrap()).unwrap();
    let original = b"existing-ass-output-must-survive";

    for karaoke in [false, true] {
        std::fs::write(&output, original).unwrap();
        let response = dispatch(
            &state,
            "export.ass",
            json!({"path": output, "karaoke": karaoke, "expected_project_origin_sha256": origin.clone()}),
            test_actor(),
        )
        .await;
        assert!(
            !response.ok,
            "empty export unexpectedly succeeded: {response:?}"
        );
        let error = response.error.unwrap();
        assert_eq!(error.code, error_codes::NOT_FOUND);
        assert!(error.cause.to_lowercase().contains("caption"), "{error:?}");
        assert_eq!(
            std::fs::read(&output).unwrap(),
            original,
            "karaoke={karaoke}"
        );
    }
}
