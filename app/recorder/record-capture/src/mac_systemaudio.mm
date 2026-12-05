// mac_systemaudio.mm — DESKTOP/SYSTEM audio capture via the macOS 14.2+ Core Audio
// process-tap API: AudioHardwareCreateProcessTap (a stereo GLOBAL tap) + a private
// aggregate device that contains the tap + an IOProc that drains the tap's audio.
//
// This uses a standard Core Audio process-tap technique. It replaces
// the ScreenCaptureKit `capturesAudio` path, which silently delivers ZERO audio buffers on
// macOS 15+/26 (the audio sample callback is never invoked in the affected configuration).
// The containing app supplies NSAudioCaptureUsageDescription so the first aggregate-device
// start can request system-audio permission. Reference: Apple's "Capturing system audio with
// Core Audio taps" sample.
//
// Exposed to the Rust recorder (macos.rs) via a tiny C ABI:
//   void*  sxc_sysaudio_start(void)                          -> opaque ctx (NULL on failure)
//   int    sxc_sysaudio_stop(ctx, &samples,&n,&channels,&rate,&first) -> 0 ok; mallocs interleaved f32
//   int    sxc_sysaudio_copy_new(ctx, &samples,&n,&channels,&rate,&first) -> 0 ok; mallocs the samples
//          that arrived since the previous call (a crash-safe copy is written while recording)
//   void   sxc_sysaudio_free(samples)
// The Rust side converts the f32 PCM to a 16-bit `system.wav` (the a_system track).

#import <Foundation/Foundation.h>
#import <CoreAudio/CoreAudio.h>
#import <CoreAudio/AudioHardwareTapping.h> // AudioHardwareCreate/DestroyProcessTap
#import <CoreAudio/CATapDescription.h>
#include <algorithm>
#include <vector>
#include <mutex>
#include <cstring>
#include <cstdlib>
#include <chrono>
#include <cstdint>
#include <limits>

namespace {

using PauseRead = size_t (*)(const void*, uint64_t, size_t, uint32_t, uint64_t, uint64_t*, size_t*);
constexpr int kTeardownFailed = -5; // Shared with macos_system_tap.rs.

struct TapCtx {
    AudioObjectID tapID = kAudioObjectUnknown;
    AudioDeviceID aggID = kAudioObjectUnknown;
    AudioDeviceIOProcID procID = nullptr;
    std::mutex mtx;
    std::vector<float> samples; // interleaved
    uint32_t channels = 2;
    double rate = 48000.0;
    std::chrono::steady_clock::time_point started;
    uint64_t first_packet_ms = std::numeric_limits<uint64_t>::max();
    PauseRead pause_read = nullptr;
    void (*pause_end)(const void*) = nullptr;
    const void* pause_context = nullptr; // Rust retains this until IOProc retirement is confirmed.
    bool abandoned = false; // Protected by mtx, like samples.
    bool maintenance_failed = false; // The mid-take close could not retire its IOProc.
    size_t copied = 0; // samples already handed out by sxc_sysaudio_copy_new
    decltype(&AudioDeviceStop) stop_device = AudioDeviceStop;
    decltype(&AudioDeviceDestroyIOProcID) destroy_ioproc = AudioDeviceDestroyIOProcID;
    decltype(&AudioHardwareDestroyAggregateDevice) destroy_aggregate = AudioHardwareDestroyAggregateDevice;
};

// IOProc: drains the tap's audio into the accumulator. Runs on a Core Audio thread; the
// mutex is uncontended during capture (Rust only locks at stop) so it never glitches.
OSStatus tap_ioproc(AudioObjectID inDevice, const AudioTimeStamp* inNow,
                    const AudioBufferList* inInputData, const AudioTimeStamp* inInputTime,
                    AudioBufferList* outOutputData, const AudioTimeStamp* inOutputTime,
                    void* inClientData) {
    (void)inDevice; (void)inNow; (void)outOutputData; (void)inOutputTime;
    TapCtx* c = static_cast<TapCtx*>(inClientData);
    if (!c || !inInputData || inInputData->mNumberBuffers == 0) return noErr;
    std::lock_guard<std::mutex> lk(c->mtx);
    if (c->abandoned) return noErr;
    const AudioBuffer* input = inInputData->mBuffers;
    const bool planar = inInputData->mNumberBuffers >= 2 && input[0].mNumberChannels == 1;
    const uint32_t channels = planar ? 2 : input[0].mNumberChannels;
    if (!channels || !input[0].mData || (planar && !input[1].mData)) return noErr;
    const size_t frame_bytes = sizeof(float) * (planar ? 1 : channels);
    const size_t bytes = planar
        ? std::min(input[0].mDataByteSize, input[1].mDataByteSize)
        : input[0].mDataByteSize;
    const size_t frames = bytes / frame_bytes;
    if (!frames) return noErr;

    size_t skip = 0, gap = 0;
    const uint64_t missing = std::numeric_limits<uint64_t>::max();
    if (c->pause_read) {
        const uint64_t stamp = inInputTime && (inInputTime->mFlags & kAudioTimeStampHostTimeValid)
            ? AudioConvertHostTimeToNanos(inInputTime->mHostTime)
            : missing;
        skip = c->pause_read(c->pause_context, stamp, frames, static_cast<uint32_t>(c->rate),
                            c->samples.size() / channels, &c->first_packet_ms, &gap);
    }
    struct EndPacket {
        TapCtx* context;
        ~EndPacket() { if (context->pause_end) context->pause_end(context->pause_context); }
    } end_packet{c};
    if (skip >= frames) return noErr;
    if (c->first_packet_ms == missing) {
        c->first_packet_ms = static_cast<uint64_t>(std::chrono::duration_cast<std::chrono::milliseconds>(
            std::chrono::steady_clock::now() - c->started).count());
    }
    c->channels = channels;
    c->samples.insert(c->samples.end(), gap * channels, 0.0f);
    const float* left = static_cast<const float*>(input[0].mData);
    if (planar) {
        const float* right = static_cast<const float*>(input[1].mData);
        c->samples.reserve(c->samples.size() + (frames - skip) * channels);
        for (size_t frame = skip; frame < frames; frame++) {
            c->samples.push_back(left[frame]);
            c->samples.push_back(right[frame]);
        }
    } else {
        c->samples.insert(c->samples.end(), left + skip * channels, left + frames * channels);
    }
    return noErr;
}

bool retire_ioproc(TapCtx* c, bool keep_prefix = false) {
    const OSStatus stopped = c->stop_device(c->aggID, c->procID);
    const OSStatus removed = c->destroy_ioproc(c->aggID, c->procID);
    if (stopped == noErr && removed == noErr) return true;

    // A callback may still hold this address. Keep the context and seal it.
    // A mid-take close retains the verified prefix for the final file.
    {
        std::lock_guard<std::mutex> lk(c->mtx);
        c->abandoned = true;
        if (!keep_prefix) std::vector<float>().swap(c->samples);
    }
    return false;
}

// UID (CFString, caller releases) of the default system OUTPUT device — the aggregate
// device's main sub-device, so the tap mixes down the audio routed there.
CFStringRef copy_default_output_uid(void) {
    AudioObjectID dev = kAudioObjectUnknown;
    UInt32 sz = sizeof(dev);
    AudioObjectPropertyAddress a = { kAudioHardwarePropertyDefaultSystemOutputDevice,
                                     kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain };
    if (AudioObjectGetPropertyData(kAudioObjectSystemObject, &a, 0, NULL, &sz, &dev) != noErr ||
        dev == kAudioObjectUnknown) return NULL;
    CFStringRef uid = NULL; UInt32 usz = sizeof(uid);
    AudioObjectPropertyAddress u = { kAudioDevicePropertyDeviceUID,
                                     kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain };
    if (AudioObjectGetPropertyData(dev, &u, 0, NULL, &usz, &uid) != noErr) return NULL;
    return uid;
}

// Apple documents the aggregate tap list as a CFArray of the HAL-reported tap UIDs.
// CATapDescription.UUID identifies the description, but it is not the property contract for
// kAudioAggregateDevicePropertyTapList. Using the actual kAudioTapPropertyUID also makes the
// aggregate start the point where macOS requests system-audio permission.
bool attach_tap_to_aggregate(AudioObjectID tapID, AudioObjectID aggID) {
    CFStringRef tapUID = NULL;
    UInt32 uidSize = sizeof(tapUID);
    AudioObjectPropertyAddress uidAddress = { kAudioTapPropertyUID,
                                               kAudioObjectPropertyScopeGlobal,
                                               kAudioObjectPropertyElementMain };
    OSStatus st = AudioObjectGetPropertyData(tapID, &uidAddress, 0, NULL, &uidSize, &tapUID);
    if (st != noErr || !tapUID) return false;

    const void* values[] = { tapUID };
    CFArrayRef tapList = CFArrayCreate(kCFAllocatorDefault, values, 1, &kCFTypeArrayCallBacks);
    if (!tapList) return false;

    AudioObjectPropertyAddress listAddress = { kAudioAggregateDevicePropertyTapList,
                                                kAudioObjectPropertyScopeGlobal,
                                                kAudioObjectPropertyElementMain };
    UInt32 listSize = sizeof(CFStringRef);
    st = AudioObjectSetPropertyData(aggID, &listAddress, 0, NULL, listSize, &tapList);
    CFRelease(tapList);
    return st == noErr;
}

} // namespace

bool start_device(TapCtx* c, bool* retirement_failed) {
    @autoreleasepool {
        // 1) Stereo GLOBAL tap excluding NO processes = capture ALL system audio. Don't mute
        //    the output (the user still hears the audio while it's tapped).
        CATapDescription* desc = [[CATapDescription alloc] initStereoGlobalTapButExcludeProcesses:@[]];
        desc.name = @"ShellX Cut System Audio";
        desc.UUID = [NSUUID UUID];
        desc.muteBehavior = CATapUnmuted;

        AudioObjectID tapID = kAudioObjectUnknown;
        OSStatus st = AudioHardwareCreateProcessTap(desc, &tapID);
        if (st != noErr || tapID == kAudioObjectUnknown) { return false; }
        c->tapID = tapID;

        // 2) Tap stream format (rate/channels) — best-effort; keep the 48 kHz stereo default.
        AudioStreamBasicDescription asbd; memset(&asbd, 0, sizeof(asbd));
        UInt32 fsz = sizeof(asbd);
        AudioObjectPropertyAddress fmt = { kAudioTapPropertyFormat,
                                           kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain };
        double next_rate = c->rate;
        uint32_t next_channels = c->channels;
        const bool got_format = AudioObjectGetPropertyData(tapID, &fmt, 0, NULL, &fsz, &asbd) == noErr;
        if (got_format && asbd.mSampleRate > 0) {
            next_rate = asbd.mSampleRate;
            if (asbd.mChannelsPerFrame > 0) next_channels = asbd.mChannelsPerFrame;
        }
        // One WAV has one format. A replacement tap that differs cannot be
        // appended to PCM already captured in this take.
        const bool known_format = got_format && asbd.mSampleRate > 0 && asbd.mChannelsPerFrame > 0;
        bool keep_prefix, same_format;
        {
            std::lock_guard<std::mutex> lk(c->mtx);
            keep_prefix = !c->samples.empty();
            same_format = !keep_prefix || (known_format && next_rate == c->rate && next_channels == c->channels);
            if (same_format) {
                c->rate = next_rate;
                c->channels = next_channels;
            }
        }
        if (!same_format) {
            AudioHardwareDestroyProcessTap(tapID);
            c->tapID = kAudioObjectUnknown;
            return false;
        }

        // 3) Private aggregate device that contains the tap (the only way to read a tap's audio).
        CFStringRef outUID = copy_default_output_uid();
        NSString* aggUID = [[NSUUID UUID] UUIDString];
        // NB: the CoreAudio aggregate/tap dictionary keys are plain C-string #defines
        // (const char*), so they're boxed with @(...) into NSStrings — NOT __bridge'd.
        // outUID is a real CFStringRef, so it IS __bridge'd.
        NSMutableDictionary* d = [@{
            @(kAudioAggregateDeviceNameKey): @"ShellX Cut Aggregate",
            @(kAudioAggregateDeviceUIDKey): aggUID,
            @(kAudioAggregateDeviceIsPrivateKey): @YES,
            @(kAudioAggregateDeviceIsStackedKey): @NO,
            @(kAudioAggregateDeviceTapAutoStartKey): @YES,
        } mutableCopy];
        if (outUID) {
            d[@(kAudioAggregateDeviceMainSubDeviceKey)] = (__bridge NSString*)outUID;
            d[@(kAudioAggregateDeviceSubDeviceListKey)] = @[ @{
                @(kAudioSubDeviceUIDKey): (__bridge NSString*)outUID,
            } ];
        }
        AudioObjectID aggID = kAudioObjectUnknown;
        st = AudioHardwareCreateAggregateDevice((__bridge CFDictionaryRef)d, &aggID);
        if (outUID) CFRelease(outUID);
        if (st != noErr || aggID == kAudioObjectUnknown) {
            AudioHardwareDestroyProcessTap(tapID);
            c->tapID = kAudioObjectUnknown;
            return false;
        }
        c->aggID = aggID;

        if (!attach_tap_to_aggregate(tapID, aggID)) {
            AudioHardwareDestroyAggregateDevice(aggID);
            AudioHardwareDestroyProcessTap(tapID);
            c->procID = nullptr;
            c->aggID = kAudioObjectUnknown;
            c->tapID = kAudioObjectUnknown;
            return false;
        }

        // 4) IOProc + start. The aggregate auto-starts the tap (TapAutoStart) and the IOProc
        //    receives the tap's audio in its input buffer list.
        st = AudioDeviceCreateIOProcID(aggID, tap_ioproc, c, &c->procID);
        if (st != noErr || !c->procID || AudioDeviceStart(aggID, c->procID) != noErr) {
            if (c->procID && !retire_ioproc(c, keep_prefix)) {
                c->maintenance_failed = keep_prefix;
                *retirement_failed = true;
                return false;
            }
            AudioHardwareDestroyAggregateDevice(aggID);
            AudioHardwareDestroyProcessTap(tapID);
            c->procID = nullptr;
            c->aggID = kAudioObjectUnknown;
            c->tapID = kAudioObjectUnknown;
            return false;
        }
        return true;
    }
}

extern "C" void* sxc_sysaudio_start_gated(PauseRead pause_read, void (*pause_end)(const void*),
                                           const void* pause_context, bool* retirement_failed) {
    *retirement_failed = false;
    TapCtx* c = new TapCtx();
    c->pause_read = pause_read;
    c->pause_end = pause_end;
    c->pause_context = pause_context;
    c->started = std::chrono::steady_clock::now();
    if (!start_device(c, retirement_failed)) {
        if (!*retirement_failed) delete c;
        return NULL;
    }
    return c;
}

// The sound worker keeps this source sealed until a new IOProc is running.
// Retained PCM and the spool cursor stay on this context for the whole take.
extern "C" int sxc_sysaudio_retire(void* h) {
    if (!h) return -1;
    TapCtx* c = static_cast<TapCtx*>(h);
    if (c->procID && !retire_ioproc(c, true)) {
        c->maintenance_failed = true;
        return kTeardownFailed;
    }
    c->procID = nullptr;
    if (c->aggID != kAudioObjectUnknown) {
        if (c->destroy_aggregate(c->aggID) != noErr) return -1;
        c->aggID = kAudioObjectUnknown;
    }
    if (c->tapID != kAudioObjectUnknown) {
        if (AudioHardwareDestroyProcessTap(c->tapID) != noErr) return -1;
        c->tapID = kAudioObjectUnknown;
    }
    return 0;
}

extern "C" int sxc_sysaudio_reopen(void* h) {
    if (!h) return -1;
    TapCtx* c = static_cast<TapCtx*>(h);
    if (c->abandoned || c->procID || c->aggID != kAudioObjectUnknown) return -1;
    bool retirement_failed = false;
    if (!start_device(c, &retirement_failed)) return retirement_failed ? kTeardownFailed : -1;
    return 0;
}

extern "C" void* sxc_sysaudio_start(void) {
    bool retirement_failed;
    return sxc_sysaudio_start_gated(nullptr, nullptr, nullptr, &retirement_failed);
}

extern "C" int sxc_sysaudio_stop(void* h, float** out_samples, uint64_t* out_count,
                                 uint32_t* out_channels, double* out_rate, uint64_t* out_first_packet_ms) {
    if (out_samples) *out_samples = nullptr;
    if (out_count) *out_count = 0;
    if (out_channels) *out_channels = 0;
    if (out_rate) *out_rate = 0.0;
    if (out_first_packet_ms) *out_first_packet_ms = std::numeric_limits<uint64_t>::max();
    if (!h) return -1;
    TapCtx* c = static_cast<TapCtx*>(h);
    if (c->procID && !retire_ioproc(c, c->maintenance_failed)) {
        // A failed mid-take retirement has already sealed this context. Keep
        // it alive for the borrowed callback, but hand the earlier PCM to Cut.
        if (c->maintenance_failed) {
            std::lock_guard<std::mutex> lk(c->mtx);
            const size_t n = c->samples.size();
            if (out_samples && out_count && out_channels && out_rate && n && n <= SIZE_MAX / sizeof(float)) {
                float* prefix = static_cast<float*>(std::malloc(n * sizeof(float)));
                if (prefix) {
                    std::memcpy(prefix, c->samples.data(), n * sizeof(float));
                    *out_samples = prefix;
                    *out_count = static_cast<uint64_t>(n);
                    *out_channels = c->channels;
                    *out_rate = c->rate;
                    if (out_first_packet_ms) *out_first_packet_ms = c->first_packet_ms;
                }
            }
            std::vector<float>().swap(c->samples);
        }
        return kTeardownFailed;
    }
    if (c->aggID != kAudioObjectUnknown) c->destroy_aggregate(c->aggID);
    if (c->tapID != kAudioObjectUnknown) AudioHardwareDestroyProcessTap(c->tapID);

    std::vector<float> samples;
    uint32_t channels = 2;
    double rate = 48000.0;
    uint64_t first_packet_ms = std::numeric_limits<uint64_t>::max();
    {
        std::lock_guard<std::mutex> lk(c->mtx);
        samples.swap(c->samples);
        channels = c->channels ? c->channels : 2;
        rate = c->rate > 0 ? c->rate : 48000.0;
        first_packet_ms = c->first_packet_ms;
    }
    delete c;

    // A null sample output is the Rust RAII guard's teardown-only path.
    if (!out_samples) return 0;
    if (!out_count || !out_channels || !out_rate) return -2;

    const size_t n = samples.size();
    if (n > SIZE_MAX / sizeof(float)) return -3;
    *out_count = static_cast<uint64_t>(n);
    *out_channels = channels;
    *out_rate = rate;
    if (out_first_packet_ms) *out_first_packet_ms = first_packet_ms;
    if (!n) return 0;

    float* buf = static_cast<float*>(std::malloc(n * sizeof(float)));
    if (!buf) {
        *out_count = 0;
        return -4;
    }
    std::memcpy(buf, samples.data(), n * sizeof(float));
    *out_samples = buf;
    return 0;
}

// Copy the samples that arrived since the previous call. The accumulator itself is
// unchanged (Stop still hands over the whole take); only a cursor moves. The copy runs
// under the IOProc's mutex and is small (about one second of audio per call).
extern "C" int sxc_sysaudio_copy_new(void* h, float** out_samples, uint64_t* out_count,
                                     uint32_t* out_channels, double* out_rate,
                                     uint64_t* out_first_packet_ms) {
    if (!h || !out_samples || !out_count || !out_channels || !out_rate || !out_first_packet_ms) return -1;
    *out_samples = nullptr;
    *out_count = 0;
    TapCtx* c = static_cast<TapCtx*>(h);
    std::lock_guard<std::mutex> lk(c->mtx);
    *out_channels = c->channels ? c->channels : 2;
    *out_rate = c->rate > 0 ? c->rate : 48000.0;
    *out_first_packet_ms = c->first_packet_ms;
    if (c->copied > c->samples.size()) c->copied = c->samples.size();
    const size_t n = c->samples.size() - c->copied;
    if (!n) return 0;
    if (n > SIZE_MAX / sizeof(float)) return -3;
    float* buf = static_cast<float*>(std::malloc(n * sizeof(float)));
    if (!buf) return -4;
    std::memcpy(buf, c->samples.data() + c->copied, n * sizeof(float));
    c->copied += n;
    *out_samples = buf;
    *out_count = static_cast<uint64_t>(n);
    return 0;
}

extern "C" void sxc_sysaudio_free(float* p) { if (p) std::free(p); }

// These hidden entry points are callable only inside the linked process. The
// stop test overrides calls only on its synthetic context. Real taps always
// use the system defaults, and neither test entry point opens a device.
namespace {
thread_local OSStatus test_stop_status = noErr;
thread_local OSStatus test_destroy_status = noErr;
}

extern "C" __attribute__((visibility("hidden")))
int sxc_test_sysaudio_stop_status(OSStatus stop, OSStatus destroy) {
    auto* c = new TapCtx();
    c->aggID = 1;
    c->procID = tap_ioproc;
    test_stop_status = stop;
    test_destroy_status = destroy;
    c->stop_device = [](AudioDeviceID, AudioDeviceIOProcID) { return test_stop_status; };
    c->destroy_ioproc = [](AudioDeviceID, AudioDeviceIOProcID) { return test_destroy_status; };
    c->destroy_aggregate = [](AudioObjectID) -> OSStatus { return noErr; };
    const int status = sxc_sysaudio_stop(c, nullptr, nullptr, nullptr, nullptr, nullptr);
    // An unconfirmed retirement retains the real callback context. This
    // synthetic context has no running callback and can be freed immediately.
    if (status == kTeardownFailed) delete c;
    return status;
}

extern "C" __attribute__((visibility("hidden")))
int sxc_test_sysaudio_failed_maintenance_prefix(float* output, uint64_t* count,
                                                uint64_t* first_ms, int* final_status) {
    auto* c = new TapCtx();
    c->aggID = 1;
    c->procID = tap_ioproc;
    c->stop_device = [](AudioDeviceID, AudioDeviceIOProcID) -> OSStatus { return -1; };
    c->destroy_ioproc = [](AudioDeviceID, AudioDeviceIOProcID) -> OSStatus { return -1; };
    c->first_packet_ms = 12;
    c->samples = {0.25f, -0.5f};
    const int retired = sxc_sysaudio_retire(c);
    float* samples = nullptr;
    uint32_t channels = 0;
    double rate = 0;
    *final_status = sxc_sysaudio_stop(c, &samples, count, &channels, &rate, first_ms);
    if (samples && *count == 2) std::copy(samples, samples + *count, output);
    sxc_sysaudio_free(samples);
    if (*final_status == kTeardownFailed) delete c;
    return retired;
}

extern "C" __attribute__((visibility("hidden")))
size_t sxc_test_sysaudio_packet(PauseRead paused, void (*end)(const void*), const void* gate,
                                          const float* input, size_t count,
                                          bool planar, uint64_t age_ns, float* output) {
    TapCtx c;
    c.pause_read = paused;
    c.pause_context = gate;
    c.pause_end = end;
    c.started = std::chrono::steady_clock::now();
    struct StereoBuffers { UInt32 count; AudioBuffer buffers[2]; } data;
    data.count = planar ? 2 : 1;
    data.buffers[0] = {planar ? 1u : 2u, static_cast<UInt32>(count * sizeof(float)), const_cast<float*>(input)};
    data.buffers[1] = {1, static_cast<UInt32>(count * sizeof(float)), const_cast<float*>(input)};
    AudioTimeStamp stamp{};
    if (age_ns != UINT64_MAX) {
        stamp.mFlags = kAudioTimeStampHostTimeValid;
        stamp.mHostTime = AudioGetCurrentHostTime() - AudioConvertNanosToHostTime(age_ns);
    }
    tap_ioproc(0, nullptr, reinterpret_cast<AudioBufferList*>(&data), &stamp, nullptr, nullptr, &c);
    std::copy(c.samples.begin(), c.samples.end(), output);
    return c.samples.size();
}
