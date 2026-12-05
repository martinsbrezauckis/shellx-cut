// Include after macos_camera_native.mm in the same translation unit.
#import <AVFoundation/AVFoundation.h>
#include <atomic>
#include <cerrno>
#include <cstring>
#include <sys/stat.h>
#include "macos_camera_paused.h"
static constexpr unsigned long long kSxcCameraRunLimit = 16ULL * 1024 * 1024 * 1024;
static std::atomic_uint_fast64_t g_sxcSuccessfulPausedSessions{0};
@interface SxcPausedCamera : NSObject <AVCaptureVideoDataOutputSampleBufferDelegate> {
@public
    AVCaptureSession *_session;
    AVCaptureVideoDataOutput *_samples;
    dispatch_queue_t _queue;
    CMClockRef _clock;
    AVAssetWriter *_writer;
    AVAssetWriterInput *_input;
    NSString *_stagePath;
    NSString *_fault;
    SxcCameraAdmit _admit;
    SxcCameraAccepted _accepted;
    void *_context;
    dispatch_semaphore_t _firstPreview, _excludedEvent, _finishedEvent;
    std::atomic_bool _closing, _lost, _failed, _emptyClosed;
    std::atomic_uint_fast64_t _closeClockNs, _generation, _completionClockNs;
    std::atomic_int _formatWidth, _formatHeight;
    SxcClosedCameraFile _witness;
    uint64_t _previewCount, _lastAcceptedCompact, _lastAcceptedPts;
    bool _sessionStarted, _finishing;
    CMSampleBufferRef _pending; // At most one retained frame.
}
- (instancetype)initWithAdmission:(SxcCameraAdmit)admit accepted:(SxcCameraAccepted)accepted
                         context:(void *)context;
- (BOOL)prepareWriterAt:(NSString *)path error:(char *)error capacity:(size_t)capacity;
- (SxcFileStatus)finishFile:(SxcClosedCameraFile *)closed error:(char *)error capacity:(size_t)capacity;
- (BOOL)consume:(CMSampleBufferRef)sample pts:(uint64_t)pts duration:(uint64_t)duration
             sessionNow:(uint64_t)now;
@end
static NSString *sxc_paused_camera_fault(SxcPausedCamera *camera);
@implementation SxcPausedCamera
- (instancetype)initWithAdmission:(SxcCameraAdmit)admit accepted:(SxcCameraAccepted)accepted
                         context:(void *)context {
    self = [super init];
    if (self) {
        _admit = admit; _accepted = accepted; _context = context;
        _queue = dispatch_queue_create("com.theshellx.cut.camera.paused.frames", DISPATCH_QUEUE_SERIAL);
        _firstPreview = dispatch_semaphore_create(0);
        _excludedEvent = dispatch_semaphore_create(0);
        _finishedEvent = dispatch_semaphore_create(0);
        _closing.store(false); _lost.store(false); _failed.store(false); _emptyClosed.store(false);
        _closeClockNs.store(0); _generation.store(0); _completionClockNs.store(0);
        _formatWidth.store(0); _formatHeight.store(0);
        std::memset(&_witness, 0, sizeof(_witness));
    }
    return self;
}
- (void)dealloc {
    if (_pending) CFRelease(_pending);
    if (_clock) CFRelease(_clock);
}
- (void)captureDeviceDisconnected:(NSNotification *)notification {
    (void)notification;
    _lost.store(true);
    dispatch_semaphore_signal(_firstPreview);
    dispatch_semaphore_signal(_excludedEvent);
}
- (void)captureSessionRuntimeError:(NSNotification *)notification {
    (void)notification;
    _lost.store(true);
    dispatch_semaphore_signal(_firstPreview);
    dispatch_semaphore_signal(_excludedEvent);
}
- (void)captureOutput:(AVCaptureOutput *)output didOutputSampleBuffer:(CMSampleBufferRef)sample
       fromConnection:(AVCaptureConnection *)connection {
    (void)output; (void)connection;
    const uint64_t pts = sxc_time_ns(CMSampleBufferGetPresentationTimeStamp(sample));
    const uint64_t duration = sxc_time_ns(CMSampleBufferGetDuration(sample));
    const uint64_t now = _clock ? sxc_time_ns(CMClockGetTime(_clock)) : 0;
    if (!_formatWidth.load() && CMSampleBufferDataIsReady(sample)) {
        CMFormatDescriptionRef format = CMSampleBufferGetFormatDescription(sample);
        const CMVideoDimensions observed = format ? CMVideoFormatDescriptionGetDimensions(format)
                                                   : CMVideoDimensions{0, 0};
        CVImageBufferRef image = CMSampleBufferGetImageBuffer(sample);
        const int width = image ? (int)CVPixelBufferGetWidth(image) : observed.width;
        const int height = image ? (int)CVPixelBufferGetHeight(image) : observed.height;
        if (width > 0 && height > 0 && width <= 16384 && height <= 16384 &&
            (!image || (width == observed.width && height == observed.height))) {
            _formatHeight.store(height);
            _formatWidth.store(width);
        }
    }
    ++_previewCount;
    if (!pts || !now || !CMSampleBufferDataIsReady(sample) || duration > UINT64_MAX - pts ||
        !_formatWidth.load() || !_formatHeight.load()) {
        _failed.store(true); _fault = @"Camera delivered an invalid sample clock or buffer";
        if (_previewCount == 1) dispatch_semaphore_signal(_firstPreview);
        dispatch_semaphore_signal(_excludedEvent);
        return;
    }
    if (_previewCount == 1) dispatch_semaphore_signal(_firstPreview);
    // Observe every callback, including before writer setup, to cache P1's epoch.
    SxcNativeAdmission observation = {};
    const int32_t observed = _admit(_context, pts, (void *)_clock, 0, &observation);
    if (observed == 5 && _closing.load() && !_witness.accepted_count) {
        _emptyClosed.store(true);
        dispatch_semaphore_signal(_excludedEvent);
    }
    if (!_writer) return;
    if (_pending) {
        const uint64_t priorPts = sxc_time_ns(CMSampleBufferGetPresentationTimeStamp(_pending));
        const uint64_t priorDuration = sxc_time_ns(CMSampleBufferGetDuration(_pending));
        // Zero duration needs the next real PTS.
        const uint64_t effective = priorDuration ? priorDuration
            : (pts > priorPts ? pts - priorPts : 0);
        if (!effective || effective > UINT64_MAX - priorPts) {
            _failed.store(true); _fault = @"Camera frame duration is unavailable";
            dispatch_semaphore_signal(_excludedEvent);
        } else {
            // Hold the earlier frame until its complete interval elapses.
            if (![self consume:_pending pts:priorPts duration:effective sessionNow:now]) return;
        }
        CFRelease(_pending);
        _pending = nullptr;
    }
    if (_failed.load() || _lost.load()) return;
    // Rust checks the complete interval against P1's exact edge.
    _pending = (CMSampleBufferRef)CFRetain(sample);
}
- (BOOL)consume:(CMSampleBufferRef)sample pts:(uint64_t)pts duration:(uint64_t)duration
             sessionNow:(uint64_t)now {
    if (!now || _failed.load() || _lost.load()) return YES;
    SxcNativeAdmission admission = {};
    // Rust must not hold its owner mutex across this callback.
    const int32_t decision = _admit(_context, pts, (void *)_clock, duration, &admission);
    if (decision == 4) return NO;
    if (decision == 0) return YES;
    if (decision == 5) {
        if (_closing.load() && !_witness.accepted_count) {
            _emptyClosed.store(true);
            dispatch_semaphore_signal(_excludedEvent);
        } else if (_witness.accepted_count) {
            _failed.store(true); _fault = @"Camera admission lost an accepted run epoch";
            dispatch_semaphore_signal(_excludedEvent);
        }
        return YES;
    }
    if (decision == 2 || decision == 3) {
        if (!_witness.first_excluded_pts_ns) {
            _witness.first_excluded_pts_ns = pts;
            _witness.first_excluded_cadence_ns = _lastAcceptedPts && pts > _lastAcceptedPts
                ? pts - _lastAcceptedPts : 0;
            if (_witness.accepted_count == 1 && _witness.first_excluded_cadence_ns)
                _witness.last_cadence_ns = _witness.first_excluded_cadence_ns;
            dispatch_semaphore_signal(_excludedEvent);
        }
        return YES;
    }
    // P1 closed_at is authoritative; native close clock is only a witness.
    if (decision != 1 || _witness.first_excluded_pts_ns || !_writer || !_input) {
        _failed.store(true); _fault = @"Camera admission or writer state was invalid";
        dispatch_semaphore_signal(_excludedEvent);
        return YES;
    }
    const uint64_t compactNs = admission.compact_ns;
    if (_lastAcceptedPts && (pts <= _lastAcceptedPts || compactNs <= _lastAcceptedCompact)) {
        _failed.store(true); _fault = @"Camera samples were out of capture order";
        dispatch_semaphore_signal(_excludedEvent);
        return YES;
    }
    if (compactNs > UINT64_MAX - duration) {
        _failed.store(true); _fault = @"Camera compact frame endpoint overflowed";
        dispatch_semaphore_signal(_excludedEvent);
        return YES;
    }
    if (!_sessionStarted) {
        [_writer startSessionAtSourceTime:CMSampleBufferGetPresentationTimeStamp(sample)];
        _sessionStarted = true;
    }
    CMSampleBufferRef appendable = sample;
    if (sxc_time_ns(CMSampleBufferGetDuration(sample)) == 0) {
        CMSampleTimingInfo actual;
        if (CMSampleBufferGetNumSamples(sample) != 1 || duration > INT64_MAX ||
            CMSampleBufferGetSampleTimingInfoArray(sample, 1, &actual, nullptr) != noErr) {
            _failed.store(true); _fault = @"Camera frame timing cannot be represented";
            dispatch_semaphore_signal(_excludedEvent); return YES;
        }
        // Duration comes from the next observed PTS.
        actual.duration = CMTimeMake(static_cast<int64_t>(duration), 1000000000);
        if (CMSampleBufferCreateCopyWithNewTiming(kCFAllocatorDefault, sample, 1,
                                                   &actual, &appendable) != noErr) {
            _failed.store(true); _fault = @"Camera frame timing copy failed";
            dispatch_semaphore_signal(_excludedEvent); return YES;
        }
    }
    const bool ready = _input.readyForMoreMediaData;
    const BOOL appended = ready && [_input appendSampleBuffer:appendable];
    if (appendable != sample) CFRelease(appendable);
    if (!appended) {
        _failed.store(true); _fault = @"Camera writer rejected a frame";
        dispatch_semaphore_signal(_excludedEvent);
        return YES;
    }
    char acceptedReason[1024] = {};
    if (_accepted(_context, pts, compactNs, acceptedReason, sizeof acceptedReason) != 0) {
        NSString *detail = acceptedReason[0] ? [NSString stringWithUTF8String:acceptedReason] : nil;
        _failed.store(true); _fault = detail ?: @"Camera first frame could not open the recording gate";
        dispatch_semaphore_signal(_excludedEvent);
        return YES;
    }
    // Only successful append updates this witness.
    if (!_witness.accepted_count) {
        _witness.first_pts_ns = pts;
        _witness.first_compact_ns = compactNs;
    }
    _witness.last_cadence_ns = _lastAcceptedPts ? pts - _lastAcceptedPts : 0;
    _witness.last_pts_ns = pts;
    _witness.last_duration_ns = duration;
    _witness.last_compact_end_ns = compactNs + duration;
    _witness.observed_last_pts_ns = pts;
    ++_witness.accepted_count;
    _lastAcceptedPts = pts;
    _lastAcceptedCompact = compactNs;
    if ((_witness.accepted_count % 30) == 0) {
        NSDictionary *attrs = [[NSFileManager defaultManager] attributesOfItemAtPath:_stagePath error:nil];
        if ([attrs[NSFileSize] unsignedLongLongValue] > kSxcCameraRunLimit) {
            _failed.store(true); _fault = @"Camera run exceeds the 16 GiB limit";
            dispatch_semaphore_signal(_excludedEvent);
        }
    }
    return YES;
}
#include "macos_camera_paused_file_core.mm"
@end
