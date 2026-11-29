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
