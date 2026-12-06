//! Round 4: the public recovery status heeds a failed journal check.

use super::status_page;
use crate::screen_record::pending_recordings::journal_tests::{id, received};

#[test]
fn the_public_recovery_status_agrees_with_the_checking_route() {
    let id = id("public");
    let (_project, capture) = received(&id, 2, true);
    std::fs::write(capture.join("checkpoints/segment-000001.mp4"), b"changed").unwrap();
    let page = status_page(capture.parent().unwrap(), None, 10).unwrap();
    let item = serde_json::to_value(&page.captures[0]).unwrap();
    assert_eq!(item["checkpoints"], 1, "{item}");
    assert!(item["receipt"].is_null(), "{item}");
    assert_ne!(item["state"], "complete", "{item}");
    assert_eq!(item["journal_problem"]["parts_kept"], 1);

    let (_project2, capture2) = received(&format!("{id}b"), 0, false);
    let page = status_page(capture2.parent().unwrap(), None, 10).unwrap();
    let item = serde_json::to_value(&page.captures[0]).unwrap();
    assert_eq!(item["recoverable"], false, "{item}");
}

/// Round 6: a plain finished file is offered even when a later part failed its
/// check; the status carries only the checked parts' length in `journal_problem`.
#[test]
fn a_finished_file_is_recoverable_under_a_changed_second_part() {
    let id = id("public-second");
    let (_project, capture) = received(&id, 2, true);
    std::fs::write(capture.join("checkpoints/segment-000001.mp4"), b"changed").unwrap();
    let page = status_page(capture.parent().unwrap(), None, 10).unwrap();
    let item = serde_json::to_value(&page.captures[0]).unwrap();
    assert_eq!(item["recoverable"], true, "{item}");
    assert_eq!(item["journal_problem"]["parts_kept"], 1, "{item}");
}
