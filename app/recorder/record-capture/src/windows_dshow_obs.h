#pragma once

#include <stddef.h>
#include <stdint.h>

// All calls belong to the same COM MTA thread. Frame callbacks run on a
// DirectShow worker thread and cease before cut_obs_destroy returns.
extern "C" {
int32_t __cdecl cut_obs_present(void);
int32_t __cdecl cut_obs_prepare(void** out, uint32_t* width, uint32_t* height,
                                  int64_t* frame_duration_100ns);
int32_t __cdecl cut_obs_start(void* owner,
                                int32_t(__cdecl* callback)(void* opaque, const uint8_t* bytes,
                                                           size_t len, int64_t timestamp_100ns),
                                void* opaque);
// Stops admission, drains callbacks, and returns Stop or the first callback
// failure. The owner remains valid and must still be destroyed exactly once.
int32_t __cdecl cut_obs_stop(void* owner);
void __cdecl cut_obs_destroy(void* owner);
}
