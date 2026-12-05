//! Locked-track checks across server routes.
use super::*;

#[path = "locked_track_classification_agent_final.rs"]
mod locked_track_classification_agent_final;
#[path = "locked_track_classification_assembly.rs"]
mod locked_track_classification_assembly;
#[path = "locked_track_classification_assembly_more.rs"]
mod locked_track_classification_assembly_more;
#[path = "locked_track_classification_capture_final.rs"]
mod locked_track_classification_capture_final;
#[path = "locked_track_classification_dub_final.rs"]
mod locked_track_classification_dub_final;
#[path = "locked_track_classification_edits.rs"]
mod locked_track_classification_edits;
#[path = "locked_track_classification_edits_more.rs"]
mod locked_track_classification_edits_more;
#[path = "locked_track_classification_exports_final.rs"]
mod locked_track_classification_exports_final;
#[path = "locked_track_classification_generated_final.rs"]
mod locked_track_classification_generated_final;
#[path = "locked_track_classification_media_final.rs"]
mod locked_track_classification_media_final;
#[path = "locked_track_classification_motion_final.rs"]
mod locked_track_classification_motion_final;
#[path = "locked_track_classification_recording.rs"]
mod locked_track_classification_recording;
#[path = "locked_track_classification_routes_final.rs"]
mod locked_track_classification_routes_final;
#[path = "locked_track_classification_routes_more.rs"]
mod locked_track_classification_routes_more;
#[path = "locked_track_classification_speech.rs"]
mod locked_track_classification_speech;

fn run_registered_case(case: impl std::future::Future<Output = ()>) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("locked-track case runtime");
    runtime.block_on(async {
        let _capture_lock = crate::screen_record::capture_test_lock().lock().await;
        case.await;
    });
}

macro_rules! invoke_locked_case {
    (case $name:literal => $module:ident::$case:ident) => {{
        eprintln!("Checking {name}", name = $name);
        run_registered_case($module::$case());
    }};
    (unix $name:literal => $module:ident::$case:ident) => {{
        #[cfg(unix)]
        {
            eprintln!("Checking {name}", name = $name);
            run_registered_case($module::$case());
        }
        #[cfg(not(unix))]
        eprintln!("{name} requires the Unix fixture", name = $name);
    }};
    (owner $name:literal) => {{
        // Saved native microphone captures are exercised by the owner fixture.
        assert!($name.starts_with("voiceover."));
    }};
}
macro_rules! locked_cases {
    ($($kind:ident $name:literal $(=> $module:ident::$case:ident)?,)*) => {
        #[test]
        fn every_registered_server_case_executes() {
            $(invoke_locked_case!($kind $name $(=> $module::$case)?);)*
        }
    };
}
include!("locked_track_cases.rs");
