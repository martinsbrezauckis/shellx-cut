// Standalone MSVC regression probe. Not compiled into record-capture.
#define CUT_OBS_STOP_TEST
#include "windows_dshow_obs.cpp"

#include <chrono>
#include <cstdio>
#include <thread>

static Owner* owner_with_stop(HRESULT status) {
    auto* owner = new Owner;
    owner->frames = new Frames(2);
    owner->needs_stop = true;
    owner->force_stop_hresult = true;
    owner->forced_stop_hresult = status;
    return owner;
}

int main() {
    if (cut_obs_stop(nullptr) != E_POINTER) return 1;

    auto* success = owner_with_stop(S_OK);
    if (cut_obs_stop(success) != S_OK || success->frames->accepting) return 2;
    if (cut_obs_stop(success) != S_OK) return 3;
    cut_obs_destroy(success);

    auto* failed_stop = owner_with_stop(E_ABORT);
    if (cut_obs_stop(failed_stop) != E_ABORT) return 4;
    if (cut_obs_stop(failed_stop) != E_ABORT) return 5;
    cut_obs_destroy(failed_stop);

    auto* failed_callback = owner_with_stop(S_OK);
    failed_callback->frames->failure = E_ACCESSDENIED;
    if (cut_obs_stop(failed_callback) != E_ACCESSDENIED) return 6;
    cut_obs_destroy(failed_callback);

    auto* drained = owner_with_stop(S_OK);
    drained->frames->in_flight = 1;
    const auto started = std::chrono::steady_clock::now();
    std::thread pending([frames = drained->frames] {
        std::this_thread::sleep_for(std::chrono::milliseconds(50));
        EnterCriticalSection(&frames->lock);
        frames->failure = E_HANDLE;
        --frames->in_flight;
        WakeAllConditionVariable(&frames->drained);
        LeaveCriticalSection(&frames->lock);
    });
    const HRESULT status = cut_obs_stop(drained);
    const auto elapsed = std::chrono::steady_clock::now() - started;
    pending.join();
    if (status != E_HANDLE || elapsed < std::chrono::milliseconds(40)) return 7;
    cut_obs_destroy(drained);
    std::printf("PASS null-pointer, success, Stop HRESULT, callback HRESULT, drain-after-failure\n");
    return 0;
}
