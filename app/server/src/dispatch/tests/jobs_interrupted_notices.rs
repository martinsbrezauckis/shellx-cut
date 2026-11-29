//! `jobs.interrupted` and `jobs.interrupted_dismiss` through the real dispatcher,
//! in an isolated state folder with no interrupted work recorded.
use super::private_home::run_with_private_home;
use super::*;

#[tokio::test]
async fn no_interrupted_work_lists_nothing_and_needs_no_project() {
    if run_with_private_home("dispatch::tests::jobs_interrupted_notices::no_interrupted_work_lists_nothing_and_needs_no_project") {
        return;
    }
    let state = AppState::new();
    let listed = dispatch(&state, "jobs.interrupted", json!({}), test_actor()).await;
    assert!(listed.ok, "{:?}", listed.error);
    assert_eq!(listed.result.unwrap(), json!({"interrupted": []}));

    let refused = dispatch(&state, "jobs.interrupted", json!({"key":"x"}), test_actor()).await;
    assert_eq!(refused.error.unwrap().code, error_codes::INVALID_ARGS);
}

#[tokio::test]
async fn dismissing_a_notice_that_is_not_there_says_how_to_list_them() {
    if run_with_private_home("dispatch::tests::jobs_interrupted_notices::dismissing_a_notice_that_is_not_there_says_how_to_list_them") {
        return;
    }
    let state = AppState::new();
    let refused = dispatch(
        &state,
        "jobs.interrupted_dismiss",
        json!({"key":"no-such-notice"}),
        test_actor(),
    )
    .await;
    assert!(!refused.ok);
    let error = refused.error.unwrap();
    assert_eq!(error.code, error_codes::NOT_FOUND);
    assert!(error.cause.contains("no-such-notice"), "{error:?}");
    assert!(
        error
            .suggested_action
            .as_deref()
            .is_some_and(|action| action.contains("jobs.interrupted")),
        "{error:?}"
    );

    let missing_key = dispatch(&state, "jobs.interrupted_dismiss", json!({}), test_actor()).await;
    assert_eq!(missing_key.error.unwrap().code, error_codes::INVALID_ARGS);
}
