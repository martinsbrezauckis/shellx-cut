// Companion to macos_camera_paused_core.mm. Include both after the legacy
// helper in the same Objective-C++ translation unit.

// Control-thread callers copy the delegate-owned message through its queue.
// The atomic failure flag alone does not synchronize later NSString updates.
static NSString *sxc_paused_camera_fault(SxcPausedCamera *camera) {
    __block NSString *fault = nil;
    dispatch_sync(camera->_queue, ^{ fault = [camera->_fault copy]; });
    return fault;
}

extern "C" uint64_t sxc_macos_camera_sample_clock(void *session_clock) {
    return session_clock ? sxc_time_ns(CMClockGetTime((CMClockRef)session_clock)) : 0;
}

extern "C" uint64_t sxc_macos_camera_paused_successful_session_count(void) {
    return g_sxcSuccessfulPausedSessions.load();
}

extern "C" uint64_t sxc_macos_camera_paused_clock_now(void *opaque,
                                                        char *error, size_t capacity) {
    @autoreleasepool {
        if (!opaque) {
            sxc_error(error, capacity, @"Camera clock has no owner"); return 0;
        }
        SxcPausedCamera *h = (__bridge SxcPausedCamera *)opaque;
        const uint64_t now = h->_clock ? sxc_time_ns(CMClockGetTime(h->_clock)) : 0;
        if (!now) sxc_error(error, capacity, @"Camera session clock is unavailable");
        return now;
    }
}

extern "C" void *sxc_macos_camera_paused_start(const char *device_uid, const char *stage_path,
                                                SxcCameraAdmit admit, SxcCameraAccepted accepted,
                                                void *context,
                                                char *error, size_t capacity) {
    @autoreleasepool {
        if (@available(macOS 12.3, *)) {} else {
            sxc_error(error, capacity, @"Camera requires a capture synchronization clock");
            return nullptr;
        }
        if (!device_uid || !stage_path || !admit || !accepted || !sxc_authorize(error, capacity)) return nullptr;
        NSString *uid = [NSString stringWithUTF8String:device_uid];
        NSString *path = [NSString stringWithUTF8String:stage_path];
        if (!uid.length || !path.length || ![path isAbsolutePath]) {
            sxc_error(error, capacity, @"Camera identity or stage path is invalid"); return nullptr;
        }
        AVCaptureDevice *selected = nil;
        for (AVCaptureDevice *candidate in sxc_video_devices()) {
            if ([candidate.uniqueID isEqualToString:uid]) { selected = candidate; break; }
        }
        if (!selected) {
            sxc_error(error, capacity, @"The selected camera is no longer connected"); return nullptr;
        }
        NSError *issue = nil;
        AVCaptureDeviceInput *input = [AVCaptureDeviceInput deviceInputWithDevice:selected error:&issue];
        if (!input) {
            sxc_error(error, capacity, issue.localizedDescription); return nullptr;
        }
        SxcPausedCamera *h = [[SxcPausedCamera alloc] initWithAdmission:admit
                                                              accepted:accepted context:context];
        h->_session = [AVCaptureSession new];
        h->_samples = [AVCaptureVideoDataOutput new];
        // AVFoundation must not build an unbounded queue of old pixels while
        // H.264 backpressure delays this serial delegate.
        h->_samples.alwaysDiscardsLateVideoFrames = YES;
        [h->_session beginConfiguration];
        if ([h->_session canSetSessionPreset:AVCaptureSessionPresetHigh])
            h->_session.sessionPreset = AVCaptureSessionPresetHigh;
        if (![h->_session canAddInput:input] || ![h->_session canAddOutput:h->_samples]) {
            [h->_session commitConfiguration];
            sxc_error(error, capacity, @"The selected camera cannot deliver a video data stream");
            return nullptr;
        }
        [h->_session addInput:input];
        [h->_session addOutput:h->_samples];
        [h->_session commitConfiguration];
        [h->_session startRunning];
        if (!h->_session.isRunning) {
            sxc_error(error, capacity, @"AVFoundation did not start the selected camera");
            return nullptr;
        }
        CMClockRef clock = h->_session.synchronizationClock;
        if (!clock || !sxc_time_ns(CMClockGetTime(clock))) {
            [h->_session stopRunning];
            sxc_error(error, capacity, @"The camera synchronization clock is unavailable");
            return nullptr;
        }
        h->_clock = (CMClockRef)CFRetain(clock);
        NSNotificationCenter *notifications = [NSNotificationCenter defaultCenter];
        [notifications addObserver:h selector:@selector(captureDeviceDisconnected:)
                            name:AVCaptureDeviceWasDisconnectedNotification object:selected];
        [notifications addObserver:h selector:@selector(captureSessionRuntimeError:)
                            name:AVCaptureSessionRuntimeErrorNotification object:h->_session];
        [h->_samples setSampleBufferDelegate:h queue:h->_queue];
        if (!sxc_wait_camera_event(h->_firstPreview, 5) || h->_lost.load() || h->_failed.load()) {
            [h->_samples setSampleBufferDelegate:nil queue:nil];
            dispatch_sync(h->_queue, ^{});
            if (h->_writer.status == AVAssetWriterStatusWriting) [h->_writer cancelWriting];
            [h->_session stopRunning];
            [notifications removeObserver:h];
            sxc_error(error, capacity, sxc_paused_camera_fault(h) ?: (h->_lost.load()
                ? @"The selected camera disconnected before its first preview frame"
                : @"AVFoundation started without a camera preview frame"));
            return nullptr;
        }
        if (![h prepareWriterAt:path error:error capacity:capacity]) {
            [h->_samples setSampleBufferDelegate:nil queue:nil];
            dispatch_sync(h->_queue, ^{});
            [h->_session stopRunning];
            [notifications removeObserver:h];
            return nullptr;
        }
        g_sxcSuccessfulPausedSessions.fetch_add(1);
        return (__bridge_retained void *)h;
    }
}

extern "C" SxcFileStatus sxc_macos_camera_pause_file(void *opaque, uint64_t close_clock_ns,
                                                       SxcClosedCameraFile *closed,
                                                       char *error, size_t capacity) {
    @autoreleasepool {
        if (closed) std::memset(closed, 0, sizeof(*closed));
        if (!opaque || !close_clock_ns) {
            sxc_error(error, capacity, @"Camera pause has no owner or clock edge");
            return SXC_CAMERA_ERROR;
        }
        SxcPausedCamera *h = (__bridge SxcPausedCamera *)opaque;
        // The current one-frame hold can still contain an admissible frame
        // even when accepted_count is zero. Decide empty cancellation inside
        // the same queue block, or drain through the excluded sample first.
        __block BOOL hasWriter = NO, failed = NO, writerFailed = NO, canceledEmpty = NO;
        __block BOOL mustAwaitBoundary = NO, alreadyExcluded = NO;
        __block NSString *fault = nil;
        dispatch_sync(h->_queue, ^{
            hasWriter = h->_writer != nil;
            if (!hasWriter) return;
            h->_witness.close_request_clock_ns = close_clock_ns;
            h->_closeClockNs.store(close_clock_ns);
            h->_closing.store(true);
            if ((failed = h->_failed.load())) {
                fault = [h->_fault copy];
                return;
            }
            if (h->_writer.status == AVAssetWriterStatusFailed) {
                writerFailed = YES;
                fault = [h->_writer.error.localizedDescription copy];
                return;
            }
            if (!h->_witness.accepted_count && !h->_pending) {
                [h->_writer cancelWriting];
                h->_writer = nil; h->_input = nil; h->_stagePath = nil;
                canceledEmpty = YES;
                return;
            }
            mustAwaitBoundary = YES;
            alreadyExcluded = h->_witness.first_excluded_pts_ns != 0;
        });
        if (!hasWriter || canceledEmpty) {
            return h->_lost.load() ? SXC_CAMERA_DEVICE_LOST : SXC_CAMERA_NO_MEDIA;
        }
        if (failed) {
            sxc_error(error, capacity, fault ?: @"Camera writer failed at Pause");
            return SXC_CAMERA_ERROR;
        }
        if (writerFailed) {
            sxc_error(error, capacity, fault ?: @"Camera writer failed before sealing");
            return SXC_CAMERA_ERROR;
        }
        if (mustAwaitBoundary && !alreadyExcluded && !h->_emptyClosed.load() && !h->_lost.load() &&
            !h->_failed.load() && !sxc_wait_camera_event(h->_excludedEvent, 15)) {
            sxc_error(error, capacity, @"Camera did not reach the exact Pause frame boundary");
            return SXC_CAMERA_ERROR;
        }
        if (h->_failed.load()) {
            sxc_error(error, capacity, sxc_paused_camera_fault(h) ?: @"Camera writer failed at Pause");
            return SXC_CAMERA_ERROR;
        }
        return [h finishFile:closed error:error capacity:capacity];
    }
}

extern "C" int32_t sxc_macos_camera_resume_file(void *opaque, const char *stage_path,
                                                 uint64_t generation, char *error, size_t capacity) {
    @autoreleasepool {
        if (!opaque || !stage_path || !generation) {
            sxc_error(error, capacity, @"Camera Resume has no owner, stage or generation"); return -1;
        }
        SxcPausedCamera *h = (__bridge SxcPausedCamera *)opaque;
        if (h->_lost.load() || !h->_session.isRunning) {
            sxc_error(error, capacity, @"The selected camera stopped before Resume"); return -1;
        }
        NSString *path = [NSString stringWithUTF8String:stage_path];
        if (!path.length) {
            sxc_error(error, capacity, @"Camera Resume stage path is invalid"); return -1;
        }
        __block BOOL hasWriter = NO;
        __block BOOL reusable = NO;
        dispatch_sync(h->_queue, ^{
            hasWriter = h->_writer != nil;
            if (!hasWriter) return;
            // Cancelled P1 generation: an empty prepared writer can be reused
            // only for the same Rust-reserved path; no sample may have entered.
            if (h->_lost.load() || h->_witness.accepted_count || h->_failed.load() ||
                h->_writer.status != AVAssetWriterStatusWriting ||
                ![h->_stagePath isEqualToString:path]) {
                return;
            }
            reusable = YES;
            std::memset(&h->_witness, 0, sizeof(h->_witness));
            h->_excludedEvent = dispatch_semaphore_create(0);
            h->_emptyClosed.store(false);
            h->_closing.store(false);
            h->_closeClockNs.store(0);
        });
        if (hasWriter) {
            if (!reusable) {
                sxc_error(error, capacity, @"Camera Resume stage changed before sealing"); return -1;
            }
            h->_generation.store(generation);
            return 0;
        }
        if (![h prepareWriterAt:path error:error capacity:capacity]) return -1;
        h->_generation.store(generation);
        return 0;
    }
}

extern "C" SxcFileStatus sxc_macos_camera_paused_shutdown(void *opaque,
                                                            SxcClosedCameraFile *closed,
                                                            int32_t *device_lost,
                                                            char *error, size_t capacity) {
    @autoreleasepool {
        if (closed) std::memset(closed, 0, sizeof(*closed));
        if (device_lost) *device_lost = 0;
        if (!opaque) {
            sxc_error(error, capacity, @"Camera shutdown has no owner"); return SXC_CAMERA_ERROR;
        }
        SxcPausedCamera *h = (__bridge SxcPausedCamera *)opaque;
        const uint64_t now = h->_clock ? sxc_time_ns(CMClockGetTime(h->_clock)) : 0;
        __block BOOL hasWriter = NO;
        dispatch_sync(h->_queue, ^{ hasWriter = h->_writer != nil; });
        SxcFileStatus status = hasWriter
            ? sxc_macos_camera_pause_file(opaque, now, closed, error, capacity)
            : SXC_CAMERA_NO_MEDIA;
        if (status == SXC_CAMERA_ERROR) return status; // Retain owner on error.
        [h->_samples setSampleBufferDelegate:nil queue:nil];
        dispatch_sync(h->_queue, ^{});
        [h->_session stopRunning];
        [[NSNotificationCenter defaultCenter] removeObserver:h];
        if (device_lost) *device_lost = h->_lost.load() ? 1 : 0;
        // All AVFoundation callbacks and writer completion have settled.
        const BOOL lost = h->_lost.load();
        (void)(__bridge_transfer SxcPausedCamera *)opaque;
        return lost ? SXC_CAMERA_DEVICE_LOST : status;
    }
}

extern "C" int32_t sxc_macos_camera_paused_abort(void *opaque, int32_t *writer_settled,
                                                  char *error, size_t capacity) {
    @autoreleasepool {
        if (writer_settled) *writer_settled = 0;
        if (!opaque) {
            sxc_error(error, capacity, @"Camera abort has no owner"); return -1;
        }
        SxcPausedCamera *h = (__bridge SxcPausedCamera *)opaque;
        // This barrier is the Rust callback lifetime fence. The callback Box
        // may be freed after return even if a writer completion is still live.
        [h->_samples setSampleBufferDelegate:nil queue:nil];
        dispatch_sync(h->_queue, ^{
            if (h->_pending) { CFRelease(h->_pending); h->_pending = nullptr; }
        });
        __block AVAssetWriter *writer = nil;
        __block AVAssetWriterInput *input = nil;
        __block uint64_t accepted = 0;
        dispatch_sync(h->_queue, ^{
            writer = h->_writer; input = h->_input;
            accepted = h->_witness.accepted_count;
        });
        BOOL settled = !writer;
        if (writer && !accepted) {
            // Only a writer with zero successful appends can safely cancel.
            [writer cancelWriting];
            settled = YES;
        } else if (writer && writer.status == AVAssetWriterStatusWriting) {
            if (!h->_finishing) {
                h->_finishing = true;
                [input markAsFinished];
                [writer finishWritingWithCompletionHandler:^{
                    h->_completionClockNs.store(
                        h->_clock ? sxc_time_ns(CMClockGetTime(h->_clock)) : 0);
                    dispatch_semaphore_signal(h->_finishedEvent);
                }];
            }
            if (!h->_completionClockNs.load())
                (void)sxc_wait_camera_event(h->_finishedEvent, 15);
            settled = writer.status != AVAssetWriterStatusWriting;
        } else if (writer) {
            settled = writer.status == AVAssetWriterStatusCompleted ||
                      writer.status == AVAssetWriterStatusFailed ||
                      writer.status == AVAssetWriterStatusCancelled;
        }
        [[NSNotificationCenter defaultCenter] removeObserver:h];
        dispatch_semaphore_t stopped = dispatch_semaphore_create(0);
        dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
            [h->_session stopRunning];
            dispatch_semaphore_signal(stopped);
        });
        const BOOL sessionStopped = sxc_wait_camera_event(stopped, 15);
        if (writer_settled) *writer_settled = settled ? 1 : 0;
        if (!settled || !sessionStopped) sxc_error(error, capacity,
            !settled ? @"Camera callback drained, but nonempty writer is unsettled; quarantine stage"
                     : @"Camera callback drained, but stopRunning timed out");
        // A still-running finishWriting block retains h until completion.
        // It no longer calls Rust and cannot admit pixels after delegate drain.
        (void)(__bridge_transfer SxcPausedCamera *)opaque;
        return settled && sessionStopped ? 0 : -1;
    }
}
