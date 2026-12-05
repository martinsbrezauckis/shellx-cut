#pragma once
#include <stdint.h>
#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct {
    uint64_t first_pts_ns, last_pts_ns, last_duration_ns, last_cadence_ns;
    uint64_t accepted_count, first_excluded_pts_ns, first_excluded_cadence_ns;
    uint64_t observed_last_pts_ns, close_request_clock_ns, writer_completion_clock_ns;
    uint64_t first_compact_ns, last_compact_end_ns;
} SxcClosedCameraFile;

typedef enum {
    SXC_CAMERA_ERROR = -1,
    SXC_CAMERA_NO_MEDIA = 0,
    SXC_CAMERA_CLOSED_FILE = 1,
    SXC_CAMERA_DEVICE_LOST = 2,
} SxcFileStatus;

typedef struct { uint64_t compact_ns, overhang_ns; } SxcNativeAdmission;
// Match macos_camera_admission.rs: -1 invalid, 0 reject, 1 append, 2 interval
// crosses close, 3 starts after close, 4 hold until the real frame end,
// 5 gate closed before this run cached any open epoch (valid empty close).
// The callback receives only timing metadata, never image bytes.
typedef int32_t (*SxcCameraAdmit)(void *context, uint64_t sample_pts_ns,
                                  void *session_clock, uint64_t duration_ns,
                                  SxcNativeAdmission *result);
typedef int32_t (*SxcCameraAccepted)(void *context, uint64_t sample_pts_ns,
                                     uint64_t compact_ns, char *reason, size_t capacity);
// Borrowed CMClockRef; valid only while the owning session/callback lives.
uint64_t sxc_macos_camera_sample_clock(void *session_clock);

// All paths are absolute UTF-8 paths reserved by the Rust no-replace stage.
// This start is separate from the legacy no-pause MovieFileOutput path.
void *sxc_macos_camera_paused_start(const char *device_uid, const char *stage_path,
                                    SxcCameraAdmit admit, SxcCameraAccepted accepted,
                                    void *context,
                                    char *error, size_t capacity);
// Private qualification counter. One successful start increments once;
// Pause/Resume on the same live session do not increment it.
uint64_t sxc_macos_camera_paused_successful_session_count(void);
uint64_t sxc_macos_camera_paused_clock_now(void *handle, char *error, size_t capacity);
SxcFileStatus sxc_macos_camera_pause_file(void *handle, uint64_t close_clock_ns,
                                           SxcClosedCameraFile *closed,
                                           char *error, size_t capacity);
int32_t sxc_macos_camera_resume_file(void *handle, const char *new_stage_path,
                                      uint64_t generation, char *error, size_t capacity);
// On failure the opaque handle remains owned by Rust. Only a successful
// shutdown consumes it, after delegate detach and callback queue drainage.
SxcFileStatus sxc_macos_camera_paused_shutdown(void *handle, SxcClosedCameraFile *closed,
                                                int32_t *device_lost, char *error, size_t capacity);
// Failure recovery only. Always detaches/drains the Rust callback, stops the
// session and consumes the handle. Nonempty output is NEVER canceled; an
// unsettled writer requires stage quarantine, not normal finalization.
int32_t sxc_macos_camera_paused_abort(void *handle, int32_t *writer_settled,
                                      char *error, size_t capacity);
#ifdef __cplusplus
}
#endif
