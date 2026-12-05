use super::*;

#[test]
fn invalid_region_refuses_before_portal_or_files_and_display_stays_admitted() {
    ensure(None).unwrap();
    ensure(CaptureRegion::new(0, 0, 32, 32, 1920, 1080)).unwrap();
    let error = ensure(CaptureRegion::new(0, 0, 2, 2, 1920, 1080)).unwrap_err();
    assert!(error.to_string().contains("32"));
}
