use super::*;
use crate::events::EventBus;
use serde_json::json;

#[test]
fn job_boundary_sanitizes_result_warnings_failures_and_verification_errors() {
    let dir = tempfile::tempdir().unwrap();
    let manager = JobManager::new(EventBus::new());
    manager.attach_project(dir.path()).unwrap();

    let job = manager.create("enrich");
    manager.finish_with_warnings(
        &job.job_id,
        json!({
            "asset": "a1",
            "warnings": [
                "transcribe: perception sidecar failed (/secret/dir/audio.wav: No such file or directory (os error 2))"
            ]
        }),
    );

    let live = manager.get(&job.job_id).unwrap();
    let serialized = serde_json::to_string(&live).unwrap();
    assert!(
        !serialized.contains("/secret/dir") && !serialized.contains("os error 2"),
        "job boundary leaked warning outside text: {serialized}"
    );
    let warnings = live.result.unwrap()["warnings"].as_array().unwrap().clone();
    assert_eq!(warnings.len(), 1);
    assert!(
        warnings[0].as_str().unwrap().contains("transcribe"),
        "{warnings:?}"
    );

    let failed = manager.create("render_queue");
    manager.fail_with_result(
        &failed.job_id,
        CutError::new("job_failed", "queue failed", "delivery failed"),
        json!({
            "failures": ["delivery 1: failed on /secret/dir/out.mp4 (os error 13)"],
            "warnings": ["delivery 1: failed on /secret/dir/out.mp4 (os error 13)"],
            "jobs": [{
                "idx": 0,
                "ok": false,
                "error": {
                    "code": "io",
                    "message": "failed on /secret/dir/out.mp4",
                    "cause": "Permission denied (os error 13)"
                }
            }],
            "verification_error": {
                "code": "sidecar",
                "message": "failed to run perception sidecar",
                "cause": "/secret/python: No such file or directory (os error 2)"
            },
            "verification_reason": "not measured, because failed on /secret/dir/out.mp4",
            "checks_skipped": "output-dependent checks not measured, because /secret/dir/out.mp4",
            "encode": {
                "encoder": "libx264",
                "hardware_requested": true,
                "hardware_used": false,
                "fallback_reason": "The hardware encoder (h264_nvenc) failed.",
                "fallback_detail": "[h264_nvenc @ 0x1] InitializeEncoder failed at /secret/dir/out.mp4 (os error 12)"
            },
            "platforms": [
                {
                    "aspect": "9:16",
                    "artifact_hash_failed": "/secret/dir/clip.srt: io: Could not read the media file '/secret/dir/clip.srt' (cause: No such file or directory (os error 2))"
                }
            ]
        }),
    );
    let failed_live = manager.get(&failed.job_id).unwrap();
    let failed_serialized = serde_json::to_string(&failed_live).unwrap();
    for needle in [
        "/secret/dir",
        "/secret/python",
        "os error 13",
        "os error 12",
        "os error 2",
        "Permission denied",
        "No such file or directory",
        "InitializeEncoder",
    ] {
        assert!(
            !failed_serialized.contains(needle),
            "fail_with_result boundary leaked `{needle}`: {failed_serialized}"
        );
    }
}
