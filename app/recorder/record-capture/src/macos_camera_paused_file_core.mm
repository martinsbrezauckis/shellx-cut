// Camera file preparation and finalization inside SxcPausedCamera implementation.
- (BOOL)prepareWriterAt:(NSString *)path error:(char *)error capacity:(size_t)capacity {
    struct stat existing;
    __block BOOL hasWriter = NO;
    dispatch_sync(_queue, ^{ hasWriter = self->_writer != nil; });
    if (!path.length || ![path isAbsolutePath] || hasWriter || !_session.isRunning ||
        lstat(path.fileSystemRepresentation, &existing) == 0 || errno != ENOENT) {
        sxc_error(error, capacity, @"Camera writer is not ready for a new run"); return NO;
    }
    AVAssetWriter *writer = [[AVAssetWriter alloc] initWithURL:[NSURL fileURLWithPath:path]
                                                     fileType:AVFileTypeMPEG4 error:nil];
    AVAssetWriterInput *input = nil;
    @try {
        NSDictionary *recommended = [_samples recommendedVideoSettingsForVideoCodecType:AVVideoCodecTypeH264
                                                              assetWriterOutputFileType:AVFileTypeMPEG4];
        if (!writer || !recommended) {
            sxc_error(error, capacity, @"Camera H.264 writer settings unavailable");
            return NO;
        }
        NSMutableDictionary *video = [recommended mutableCopy];
        const int width = _formatWidth.load(), height = _formatHeight.load();
        if (width <= 0 || height <= 0 || width > 16384 || height > 16384) {
            sxc_error(error, capacity, @"Live camera sample dimensions are unavailable"); return NO;
        }
        video[AVVideoWidthKey] = @(width);
        video[AVVideoHeightKey] = @(height);
        NSMutableDictionary *compression = [video[AVVideoCompressionPropertiesKey] mutableCopy]
            ?: [NSMutableDictionary dictionary];
        compression[AVVideoAllowFrameReorderingKey] = @NO;
        compression[AVVideoProfileLevelKey] = AVVideoProfileLevelH264MainAutoLevel;
        compression[AVVideoMaxKeyFrameIntervalDurationKey] = @1.0;
        video[AVVideoCompressionPropertiesKey] = compression;
        if (![writer canApplyOutputSettings:video forMediaType:AVMediaTypeVideo]) {
            sxc_error(error, capacity, @"Camera H.264 settings were refused"); return NO;
        }
        input = [AVAssetWriterInput assetWriterInputWithMediaType:AVMediaTypeVideo
                                                   outputSettings:video];
    } @catch (__unused NSException *exception) {
        sxc_error(error, capacity, @"Camera writer settings exception");
        return NO;
    }
    if (!input) {
        sxc_error(error, capacity, @"Camera writer did not create an H.264 input"); return NO;
    }
    input.expectsMediaDataInRealTime = YES;
    if (![writer canAddInput:input]) {
        sxc_error(error, capacity, @"Camera writer cannot accept video input"); return NO;
    }
    [writer addInput:input];
    if (![writer startWriting]) {
        sxc_error(error, capacity, @"Camera writer could not start");
        return NO;
    }
    dispatch_sync(_queue, ^{
        self->_writer = writer; self->_input = input; self->_stagePath = [path copy];
        self->_sessionStarted = false; self->_finishing = false;
        self->_lastAcceptedPts = 0; self->_lastAcceptedCompact = 0;
        std::memset(&self->_witness, 0, sizeof(self->_witness));
        self->_failed.store(false); self->_fault = nil;
        self->_closing.store(false); self->_closeClockNs.store(0);
        self->_emptyClosed.store(false);
        self->_completionClockNs.store(0);
        self->_excludedEvent = dispatch_semaphore_create(0);
        self->_finishedEvent = dispatch_semaphore_create(0);
    });
    return YES;
}

- (SxcFileStatus)finishFile:(SxcClosedCameraFile *)closed error:(char *)error capacity:(size_t)capacity {
    // First excluded sample has crossed the serial data queue.
    __block AVAssetWriter *current = nil;
    __block BOOL failed = NO, writerFailed = NO, canceledEmpty = NO, shouldStartFinish = NO;
    dispatch_sync(_queue, ^{
        current = self->_writer;
        if (!current) return;
        if ((failed = self->_failed.load())) return;
        if (current.status == AVAssetWriterStatusFailed) {
            writerFailed = YES; return;
        }
        if (!self->_witness.accepted_count) {
            [current cancelWriting]; // Prepared writer has no sample payload.
            self->_writer = nil; self->_input = nil; self->_stagePath = nil;
            if (self->_pending) { CFRelease(self->_pending); self->_pending = nullptr; }
            canceledEmpty = YES; return;
        }
        if (!self->_finishing) {
            self->_finishing = true; [self->_input markAsFinished]; shouldStartFinish = YES;
        }
    });
    if (!current) return SXC_CAMERA_NO_MEDIA;
    if (failed || writerFailed) {
        sxc_error(error, capacity, @"Camera writer failed before sealing"); return SXC_CAMERA_ERROR;
    }
    if (canceledEmpty) return _lost.load() ? SXC_CAMERA_DEVICE_LOST : SXC_CAMERA_NO_MEDIA;
    if (shouldStartFinish) {
        [current finishWritingWithCompletionHandler:^{
            self->_completionClockNs.store(self->_clock ? sxc_time_ns(CMClockGetTime(self->_clock)) : 0);
            dispatch_semaphore_signal(self->_finishedEvent);
        }];
    }
    // A retry checks completion since the semaphore is one-shot.
    if (!_completionClockNs.load() && !sxc_wait_camera_event(_finishedEvent, 15)) {
        sxc_error(error, capacity, @"Camera writer completion timed out; staged evidence retained");
        return SXC_CAMERA_ERROR; // Handle and callback context remain live.
    }
    __block uint64_t completionClockNs = 0;
    __block AVAssetWriterStatus writerStatus = AVAssetWriterStatusUnknown;
    __block NSString *stagePath = nil;
    dispatch_sync(_queue, ^{
        completionClockNs = self->_completionClockNs.load();
        self->_witness.writer_completion_clock_ns = completionClockNs;
        writerStatus = self->_writer.status;
        stagePath = [self->_stagePath copy];
    });
    if (writerStatus != AVAssetWriterStatusCompleted || !completionClockNs) {
        sxc_error(error, capacity, @"Camera writer did not finish"); return SXC_CAMERA_ERROR;
    }
    NSDictionary *attrs = [[NSFileManager defaultManager] attributesOfItemAtPath:stagePath error:nil];
    const unsigned long long bytes = [attrs[NSFileSize] unsignedLongLongValue];
    if (!bytes || bytes > kSxcCameraRunLimit) {
        sxc_error(error, capacity, @"Camera run is empty or exceeds the 16 GiB limit"); return SXC_CAMERA_ERROR;
    }
    dispatch_sync(_queue, ^{
        if (closed) *closed = self->_witness;
        self->_writer = nil; self->_input = nil; self->_stagePath = nil;
        if (self->_pending) { CFRelease(self->_pending); self->_pending = nullptr; }
    });
    return _lost.load() ? SXC_CAMERA_DEVICE_LOST : SXC_CAMERA_CLOSED_FILE;
}
