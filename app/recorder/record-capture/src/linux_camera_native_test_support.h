/* Native test seams share the camera owner translation unit and its static helpers. */
/* Internal ABI regression: exercise the actual pre-encoder timestamp probe
   without opening a V4L2 device or creating a media artifact. */
static GstPadProbeReturn test_sample(SxcCameraRun *run, GstClockTime pts) {
    GstBuffer *buffer = gst_buffer_new();
    GST_BUFFER_PTS(buffer) = pts;
    GST_BUFFER_DURATION(buffer) = GST_SECOND / 30;
    GstPadProbeInfo info = { 0 };
    info.type = GST_PAD_PROBE_TYPE_BUFFER;
    info.data = buffer;
    GstPadProbeReturn result = observe(NULL, &info, run);
    gst_buffer_unref(buffer);
    return result;
}

int sxc_linux_camera_test_timestamp_contract(void) {
    if (!gst_init_check(NULL, NULL, NULL)) return -1;
    SxcCameraRun run = { 0 };
    g_mutex_init(&run.mutex);
    run.intervals = g_array_new(FALSE, FALSE, sizeof(SxcInterval));
    run.pipeline = gst_pipeline_new("camera-timestamp-test");
    if (!run.pipeline) { g_array_free(run.intervals, TRUE); g_mutex_clear(&run.mutex); return -1; }
    gst_element_set_base_time(run.pipeline, 1000 * GST_SECOND);
    gst_segment_init(&run.segment, GST_FORMAT_TIME);
    run.has_segment = TRUE;
    run.opened = TRUE;
    run.width = 640; run.height = 480; run.fps_num = 30; run.fps_den = 1;
    int result = 0;
    if (test_sample(&run, 0) != GST_PAD_PROBE_OK || run.intervals->len != 1 || run.bad)
        result = 1;
    if (test_sample(&run, 0) != GST_PAD_PROBE_DROP || run.intervals->len != 1 || run.bad)
        result = 2;
    if (test_sample(&run, GST_SECOND / 30) != GST_PAD_PROBE_OK ||
        run.intervals->len != 2 || run.bad) result = 3;
    if (!fresh_last_interval(&run, 1000 * GST_SECOND + 2 * GST_SECOND, 2000) ||
        fresh_last_interval(&run, 1000 * GST_SECOND + 15 * GST_SECOND, 2000) ||
        fresh_last_interval(&run, GST_CLOCK_TIME_NONE, 2000)) result = 4;
    /* EOS may deliver a valid frame later than the Stop-request clock. The
       already fresh snapshot remains valid, while the later frame still has
       to pass the native timestamp observer. */
    gboolean fresh_at_stop = fresh_last_interval(&run, 1000 * GST_SECOND + GST_SECOND, 2000);
    if (test_sample(&run, 2 * GST_SECOND) != GST_PAD_PROBE_OK ||
        run.intervals->len != 3 || run.bad || !fresh_at_stop ||
        fresh_last_interval(&run, 1000 * GST_SECOND + GST_SECOND, 2000)) result = 7;
    gboolean stale_at_stop = fresh_last_interval(&run, 1000 * GST_SECOND + 15 * GST_SECOND, 2000);
    if (test_sample(&run, 14 * GST_SECOND) != GST_PAD_PROBE_OK ||
        run.intervals->len != 4 || run.bad || stale_at_stop ||
        !fresh_last_interval(&run, 1000 * GST_SECOND + 15 * GST_SECOND, 2000) ||
        fresh_last_interval(&run, GST_CLOCK_TIME_NONE, 2000)) result = 8;
    if (test_sample(&run, GST_SECOND / 60) != GST_PAD_PROBE_DROP || !run.bad ||
        run.intervals->len != 4) result = 5;
    run.bad = FALSE;
    if (test_sample(&run, GST_CLOCK_TIME_NONE) != GST_PAD_PROBE_DROP || !run.bad ||
        run.intervals->len != 4) result = 6;
    gst_object_unref(run.pipeline);
    g_array_free(run.intervals, TRUE);
    g_mutex_clear(&run.mutex);
    return result;
}

static int test_camera_picture_accepted(void *user, guint64 mono) {
    guint *accepted = user;
    if (mono != 123) return -1;
    ++*accepted;
    return 0;
}

/* Real x264/h264parse output carries a different PTS origin from raw video. */
int sxc_linux_camera_test_encoded_resume_picture(void) {
    if (!gst_init_check(NULL, NULL, NULL)) return 1;
    GError *error = NULL;
    GstElement *pipeline = gst_parse_launch(
        "videotestsrc num-buffers=1 ! video/x-raw,format=I420,width=64,height=64 ! "
        "x264enc tune=zerolatency bframes=0 ! h264parse name=parsed ! fakesink", &error);
    if (error || !pipeline) {
        g_clear_error(&error);
        if (pipeline) gst_object_unref(pipeline);
        return 2;
    }
    guint accepted = 0;
    SxcCameraRun run = { 0 };
    g_mutex_init(&run.mutex);
    run.pending_first_mono = 123;
    run.pending_first_running = 0;
    run.accepted = test_camera_picture_accepted;
    run.gate_user = &accepted;
    GstElement *parse = gst_bin_get_by_name(GST_BIN(pipeline), "parsed");
    GstPad *pad = gst_element_get_static_pad(parse, "src");
    gulong probe = gst_pad_add_probe(pad, GST_PAD_PROBE_TYPE_BUFFER, observe_encoded, &run, NULL);
    GstBus *bus = gst_element_get_bus(pipeline);
    GstMessage *message = NULL;
    if (gst_element_set_state(pipeline, GST_STATE_PLAYING) != GST_STATE_CHANGE_FAILURE)
        message = gst_bus_timed_pop_filtered(bus, 2 * GST_SECOND, GST_MESSAGE_EOS | GST_MESSAGE_ERROR);
    gst_element_set_state(pipeline, GST_STATE_NULL);
    int result = message && GST_MESSAGE_TYPE(message) == GST_MESSAGE_EOS &&
        accepted == 1 && !run.pending_first_mono && !run.bad ? 0 : 3;
    if (message) gst_message_unref(message);
    gst_pad_remove_probe(pad, probe);
    gst_object_unref(bus);
    gst_object_unref(pad);
    gst_object_unref(parse);
    gst_object_unref(pipeline);
    g_mutex_clear(&run.mutex);
    return result;
}

/* A native Stop that starts after screen finalization still checks the exact
   shared terminal cut. The synthetic accepted frame ends at that cut; the
   writer is invoked three seconds later, beyond the normal two-second gap. */
static int terminal_fixture_gate(void *user, guint64 at, guint64 *shift) {
    (void)user; (void)at; (void)shift; return 0;
}
int sxc_linux_camera_test_delayed_terminal_cut(void) {
    if (!gst_init_check(NULL, NULL, NULL)) return 2;
    SxcCameraRun *run = g_new0(SxcCameraRun, 1);
    g_mutex_init(&run->mutex);
    run->intervals = g_array_new(FALSE, FALSE, sizeof(SxcInterval));
    run->pipeline = gst_parse_launch("videotestsrc is-live=true ! fakesink sync=false", NULL);
    run->clock = g_object_new(GST_TYPE_SYSTEM_CLOCK, "clock-type", GST_CLOCK_TYPE_MONOTONIC, NULL);
    if (!run->pipeline || !run->clock) { release_run(run); return 3; }
    gst_pipeline_use_clock(GST_PIPELINE(run->pipeline), run->clock);
    if (gst_element_set_state(run->pipeline, GST_STATE_PLAYING) == GST_STATE_CHANGE_FAILURE) {
        gst_element_set_state(run->pipeline, GST_STATE_NULL); release_run(run); return 4;
    }
    GstClockTime now = gst_clock_get_time(run->clock);
    if (!GST_CLOCK_TIME_IS_VALID(now) || now < 4 * GST_SECOND) {
        gst_element_set_state(run->pipeline, GST_STATE_NULL); release_run(run); return 5;
    }
    GstClockTime cut = now - 3 * GST_SECOND;
    SxcInterval accepted = { cut - GST_SECOND / 30, cut };
    g_array_append_val(run->intervals, accepted);
    run->opened = TRUE; run->has_seen = TRUE; run->last_seen = accepted.start;
    run->gate = terminal_fixture_gate;
    if (!fresh_last_interval(run, cut, 2000) ||
        fresh_last_interval(run, now, 2000)) {
        gst_element_set_state(run->pipeline, GST_STATE_NULL); release_run(run); return 6;
    }
    int status = sxc_linux_camera_stop(run, 1000, 2000, cut);
    if (sxc_linux_camera_retired(run)) release_run(run);
    return status == 0 ? 0 : 7;
}

/* Internal ABI test seam: a real GStreamer source that emits EOS, no buffers. */
SxcCameraRun *sxc_linux_camera_test_empty(void) {
    if (!gst_init_check(NULL, NULL, NULL)) return NULL;
    SxcCameraRun *run = g_new0(SxcCameraRun, 1);
    g_mutex_init(&run->mutex);
    run->intervals = g_array_new(FALSE, FALSE, sizeof(SxcInterval));
    run->pipeline = gst_pipeline_new("empty-camera-test");
    run->source = gst_element_factory_make("fakesrc", NULL);
    GstElement *sink = gst_element_factory_make("fakesink", NULL);
    if (!run->pipeline || !run->source || !sink) {
        if (sink) gst_object_unref(sink);
        if (run->source) { gst_object_unref(run->source); run->source = NULL; }
        release_run(run);
        return NULL;
    }
    g_object_set(run->source, "num-buffers", 0, NULL);
    gst_bin_add_many(GST_BIN(run->pipeline), run->source, sink, NULL);
    if (!gst_element_link(run->source, sink) ||
        gst_element_set_state(run->pipeline, GST_STATE_PLAYING) == GST_STATE_CHANGE_FAILURE) {
        if (gst_element_set_state(run->pipeline, GST_STATE_NULL) == GST_STATE_CHANGE_FAILURE) return run;
        release_run(run);
        return NULL;
    }
    return run;
}
