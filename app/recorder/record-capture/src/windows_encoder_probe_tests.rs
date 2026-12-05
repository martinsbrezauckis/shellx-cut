use super::*;

#[test]
fn region_preflight_prepares_crop_instead_of_parent_without_capturing_a_display() {
    let crop = crate::CaptureRegion::new(160, 120, 640, 360, 3840, 2160).unwrap();
    let ready = prepare_region_crop(crop, 60, |width, height, fps| {
        assert_eq!((width, height, fps), (640, 360, 60));
        Ok(())
    });
    assert!(ready.ready);
    assert_eq!((ready.width, ready.height), (Some(640), Some(360)));
}
