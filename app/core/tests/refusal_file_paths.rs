use cut_core::store::ProjectStore;

#[test]
fn project_save_names_the_file() {
    let root = tempfile::tempdir().unwrap();
    let project = ProjectStore::create(root.path(), "example", None).unwrap();
    let expected = project.dir.join("project.json");
    std::fs::rename(&project.dir, root.path().join("moved.cutproj")).unwrap();
    let error = project.save().unwrap_err();
    assert!(
        error.message.contains(&expected.display().to_string()),
        "{}",
        error.message
    );
    assert!(error.message.contains("save"), "{}", error.message);
    assert!(error.suggested_action.is_some());
}

#[test]
fn import_read_names_the_media_file() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("missing.mov");
    let error = cut_core::hash_file(&path).unwrap_err();
    assert!(
        error.message.contains(&path.display().to_string()),
        "{}",
        error.message
    );
    assert!(error.message.contains("read"), "{}", error.message);
    assert!(error.suggested_action.is_some());
}

#[test]
fn a_file_operation_names_the_file_but_keeps_native_details_off_the_wire() {
    let path = std::path::Path::new("/some/dir/project.json");
    let error = cut_core::CutError::file_operation(
        "save the project file",
        path,
        std::io::Error::from_raw_os_error(2),
    );
    assert_eq!(
        error.message,
        "Could not save the project file '/some/dir/project.json'. The file or folder was not found"
    );
    let diagnostic = error.io_diagnostic.as_ref().unwrap();
    assert_eq!(diagnostic.kind, std::io::ErrorKind::NotFound);
    assert_eq!(diagnostic.native_code, Some(2));
    let wire = serde_json::to_string(&error).unwrap();
    assert!(
        !wire.contains("os error") && !wire.contains("native_code"),
        "{wire}"
    );
    assert!(matches!(
        error.marker,
        Some(cut_core::ErrorMarker::PathInText(_))
    ));
}
