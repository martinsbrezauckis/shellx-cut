/* Explicit-use V4L2 camera owner. No function here is called by passive Doctor. */
#define _POSIX_C_SOURCE 200809L
#define SXC_CAMERA_PAUSE_GATE 1
#include <gst/gst.h>
#include <gst/gstsystemclock.h>
#include <glib-object.h>
#include <linux/videodev2.h>
#include <sys/ioctl.h>
#include <sys/stat.h>
#include <time.h>
#include <string.h>

typedef struct { guint64 start, end; } SxcInterval;
/* Callback returns 1 + a completed-pause shift, 0 to drop, -1 to fail closed. */
typedef int (*SxcCameraGate)(void *, guint64, guint64 *);
typedef int (*SxcCameraAccepted)(void *, guint64);
typedef struct {
    GstElement *pipeline, *source;
    GstPad *pad;
    gulong probe_id;
    GstPad *encoded_pad;
    gulong encoded_probe_id;
    GstClock *clock;
    GMutex mutex;
    GArray *intervals, *shifts;
    SxcCameraGate gate;
    SxcCameraAccepted accepted;
    void *gate_user;
    guint64 gst_anchor, mono_anchor, last_seen, pause_start, encoder_shift_origin;
    guint64 pending_first_mono, pending_first_running;
    gboolean has_seen, has_pause, stream_stale;
    GstSegment segment;
    gboolean has_segment, opened, bad, stopped;
    dev_t expected_rdev;
    ino_t expected_inode;
    guint width, height, fps_num, fps_den;
    char diagnosis[256];
} SxcCameraRun;

static void fail(SxcCameraRun *run) {
    g_mutex_lock(&run->mutex);
    run->bad = TRUE;
    g_mutex_unlock(&run->mutex);
}

static void bus_diagnosis(SxcCameraRun *run, GstMessage *message) {
    if (!message || GST_MESSAGE_TYPE(message) != GST_MESSAGE_ERROR) return;
    GError *error = NULL;
    gchar *debug = NULL;
    gst_message_parse_error(message, &error, &debug);
    if (error && error->message) g_strlcpy(run->diagnosis, error->message, sizeof run->diagnosis);
    g_clear_error(&error);
    g_free(debug);
}

int sxc_linux_camera_validate_fd(gint fd, guint64 expected_rdev, guint64 expected_inode) {
    struct stat st;
    struct v4l2_capability cap;
    memset(&cap, 0, sizeof cap);
    if (fstat(fd, &st) != 0 || !S_ISCHR(st.st_mode) ||
        st.st_rdev != (dev_t)expected_rdev || st.st_ino != (ino_t)expected_inode ||
        ioctl(fd, VIDIOC_QUERYCAP, &cap) != 0 ||
        !((cap.capabilities & V4L2_CAP_DEVICE_CAPS ? cap.device_caps : cap.capabilities)
          & V4L2_CAP_VIDEO_CAPTURE)) return 0;
    return 1;
}

static void prepare_format(GstElement *source, gint fd, GstCaps *caps, gpointer user) {
    (void)source; (void)caps;
    SxcCameraRun *run = user;
    if (!sxc_linux_camera_validate_fd(fd, run->expected_rdev, run->expected_inode)) {
        fail(run);
        return;
    }
    g_mutex_lock(&run->mutex);
    run->opened = TRUE;
    g_mutex_unlock(&run->mutex);
}

#include "linux_camera_probe.h"

static void release_run(SxcCameraRun *run) {
    if (!run) return;
    if (run->pad && run->probe_id) gst_pad_remove_probe(run->pad, run->probe_id);
    if (run->encoded_pad && run->encoded_probe_id)
        gst_pad_remove_probe(run->encoded_pad, run->encoded_probe_id);
    if (run->source) g_signal_handlers_disconnect_by_data(run->source, run);
    if (run->pad) gst_object_unref(run->pad);
    if (run->encoded_pad) gst_object_unref(run->encoded_pad);
    if (run->pipeline) gst_object_unref(run->pipeline);
    if (run->clock) gst_object_unref(run->clock);
    if (run->intervals) g_array_free(run->intervals, TRUE);
    if (run->shifts) g_array_free(run->shifts, TRUE);
    g_mutex_clear(&run->mutex);
    g_free(run);
}

/* Returns only an owned, running pipeline. The caller must invoke stop before free. */
int sxc_linux_camera_clock_pair(SxcCameraRun *, guint64 *, guint64 *);

SxcCameraRun *sxc_linux_camera_start_gated(const char *device, guint64 rdev, guint64 inode,
    const char *output, char *reason, guint reason_size, SxcCameraGate gate,
    SxcCameraAccepted accepted, int starts_paused, void *user) {
    if (reason && reason_size) reason[0] = '\0';
    if (!device || !output || (starts_paused && !gate) ||
        !gst_init_check(NULL, NULL, NULL)) return NULL;
    SxcCameraRun *run = g_new0(SxcCameraRun, 1);
    g_mutex_init(&run->mutex);
    run->intervals = g_array_new(FALSE, FALSE, sizeof(SxcInterval));
    run->gate = gate; run->accepted = accepted; run->gate_user = user;
    if (gate) run->shifts = g_array_new(FALSE, FALSE, sizeof(guint64));
    gst_segment_init(&run->segment, GST_FORMAT_TIME);
    run->expected_rdev = (dev_t)rdev;
    run->expected_inode = (ino_t)inode;
    run->pipeline = gst_pipeline_new("cut-camera");
    run->source = gst_element_factory_make("v4l2src", "selected-camera");
    GstElement *raw = gst_element_factory_make("capsfilter", NULL);
    GstElement *convert = gst_element_factory_make("videoconvert", NULL);
    GstElement *encoder = gst_element_factory_make("x264enc", NULL);
    GstElement *parse = gst_element_factory_make("h264parse", NULL);
    GstElement *mux = gst_element_factory_make("mp4mux", NULL);
    GstElement *sink = gst_element_factory_make("filesink", NULL);
    gboolean added = FALSE;
    if (!run->pipeline || !run->source || !raw || !convert || !encoder || !parse || !mux || !sink)
        goto fail_start;
    GstCaps *caps = gst_caps_from_string("video/x-raw");
    g_object_set(raw, "caps", caps, NULL);
    gst_caps_unref(caps);
    g_object_set(run->source, "device", device, NULL);
    g_object_set(encoder, "tune", 0x4 /* zerolatency */, "bframes", 0,
                 "key-int-max", 30, NULL);
    g_object_set(sink, "location", output, "sync", FALSE, NULL);
    g_signal_connect(run->source, "prepare-format", G_CALLBACK(prepare_format), run);
    gst_bin_add_many(GST_BIN(run->pipeline), run->source, raw, convert, encoder, parse, mux, sink, NULL);
    added = TRUE;
    if (!gst_element_link_many(run->source, raw, convert, encoder, parse, mux, sink, NULL)) goto fail_start;
    run->pad = gst_element_get_static_pad(convert, "src");
    if (!run->pad) goto fail_start;
    run->probe_id = gst_pad_add_probe(run->pad,
        GST_PAD_PROBE_TYPE_BUFFER | GST_PAD_PROBE_TYPE_EVENT_DOWNSTREAM, observe, run, NULL);
    if (!run->probe_id) goto fail_start;
    if (gate) {
        run->encoded_pad = gst_element_get_static_pad(parse, "src");
        if (!run->encoded_pad) goto fail_start;
        run->encoded_probe_id = gst_pad_add_probe(run->encoded_pad,
            GST_PAD_PROBE_TYPE_BUFFER, observe_encoded, run, NULL);
        if (!run->encoded_probe_id) goto fail_start;
    }
    run->clock = g_object_new(GST_TYPE_SYSTEM_CLOCK, "clock-type", GST_CLOCK_TYPE_MONOTONIC, NULL);
    if (!run->clock) goto fail_start;
    gst_pipeline_use_clock(GST_PIPELINE(run->pipeline), run->clock);
    if (starts_paused) {
        run->pause_start = gst_clock_get_time(run->clock);
        run->has_pause = GST_CLOCK_TIME_IS_VALID(run->pause_start);
        if (!run->has_pause) goto fail_start;
    }
    if (gate && sxc_linux_camera_clock_pair(run, &run->gst_anchor, &run->mono_anchor))
        goto fail_start;
    if (gst_element_set_state(run->pipeline, GST_STATE_PLAYING) == GST_STATE_CHANGE_FAILURE)
        goto fail_start;
    return run;
fail_start:
    if (run->pipeline) {
        GstBus *bus = gst_element_get_bus(run->pipeline);
        if (bus) {
            GstMessage *message = gst_bus_pop_filtered(bus, GST_MESSAGE_ERROR);
            bus_diagnosis(run, message);
            if (message) gst_message_unref(message);
            gst_object_unref(bus);
        }
    }
    if (reason && reason_size) g_strlcpy(reason, run->diagnosis, reason_size);
    if (!added) {
        if (raw) gst_object_unref(raw);
        if (convert) gst_object_unref(convert);
        if (encoder) gst_object_unref(encoder);
        if (parse) gst_object_unref(parse);
        if (mux) gst_object_unref(mux);
        if (sink) gst_object_unref(sink);
        if (run->source) { gst_object_unref(run->source); run->source = NULL; }
    }
    if (run->pipeline && gst_element_set_state(run->pipeline, GST_STATE_NULL) == GST_STATE_CHANGE_FAILURE) {
        fail(run);
        return run; /* Rust retains callback and writer ownership on failed shutdown. */
    }
    release_run(run);
    return NULL;
}

/* Ungated callers retain exactly the original writer and timestamp path. */
SxcCameraRun *sxc_linux_camera_start(const char *device, guint64 rdev, guint64 inode,
    const char *output, char *reason, guint reason_size) {
    return sxc_linux_camera_start_gated(device, rdev, inode, output, reason, reason_size,
        NULL, NULL, 0, NULL);
}

/* The worker calls this only after the coordinator has closed its shared gate.
   Taking the observer mutex is the actual pre-encoder seal acknowledgement.
   The supplied press instant is CLOCK_MONOTONIC, not a compact timestamp. */
int sxc_linux_camera_boundary(SxcCameraRun *run, guint64 mono_at, int pause) {
    if (!run || !run->gate || run->stopped) return -1;
    GstBus *bus = gst_element_get_bus(run->pipeline);
    GstMessage *message = gst_bus_pop_filtered(bus, GST_MESSAGE_ERROR | GST_MESSAGE_EOS);
    if (message) {
        bus_diagnosis(run, message);
        gst_message_unref(message);
        fail(run);
    }
    gst_object_unref(bus);
    g_mutex_lock(&run->mutex);
    guint64 at = 0;
    gboolean mapped = camera_clock_map(mono_at, run->mono_anchor, run->gst_anchor, &at);
    GstClockTime now = gst_clock_get_time(run->clock);
    gboolean ready = !run->bad && run->opened && run->has_seen && mapped &&
        GST_CLOCK_TIME_IS_VALID(now) && at <= now;
    if (pause && ready && !run->has_pause) { run->pause_start = at; run->has_pause = TRUE; }
    if (!pause) ready = ready && run->has_pause && run->last_seen <= now &&
        now - run->last_seen <= 2 * GST_SECOND;
    g_mutex_unlock(&run->mutex);
    return ready ? 0 : -1;
}

const char *sxc_linux_camera_missing_plugin(void) {
    if (!gst_init_check(NULL, NULL, NULL)) return "GStreamer initialization";
    const char *names[] = { "v4l2src", "capsfilter", "videoconvert", "x264enc",
                            "h264parse", "mp4mux", "filesink" };
    for (guint i = 0; i < G_N_ELEMENTS(names); ++i) {
        GstElementFactory *factory = gst_element_factory_find(names[i]);
        if (!factory) return names[i];
        gst_object_unref(factory);
    }
    return NULL;
}

/* A bounded wait observes admitted native samples, never file growth or arrival time. */
int sxc_linux_camera_first(SxcCameraRun *run, guint timeout_ms) {
    if (!run) return -1;
    GstBus *bus = gst_element_get_bus(run->pipeline);
    guint elapsed = 0;
    while (elapsed <= timeout_ms) {
        GstMessage *message = gst_bus_timed_pop_filtered(bus, 10 * GST_MSECOND,
            GST_MESSAGE_ERROR | GST_MESSAGE_EOS);
        if (message) {
            bus_diagnosis(run, message);
            gst_message_unref(message);
            gst_object_unref(bus);
            return -1;
        }
        g_mutex_lock(&run->mutex);
        gboolean ready = (run->intervals->len > 0 || (run->gate && run->has_seen)) &&
            !run->bad && run->opened;
        gboolean bad = run->bad;
        g_mutex_unlock(&run->mutex);
        if (ready) { gst_object_unref(bus); return 0; }
        if (bad) { gst_object_unref(bus); return -1; }
        elapsed += 10;
    }
    gst_object_unref(bus);
    g_mutex_lock(&run->mutex);
    gboolean opened = run->opened;
    g_mutex_unlock(&run->mutex);
    return opened ? 1 : 2;
}

/* A fully stalled stream must not seal as one frame after a long recording.
   Call under the observation mutex at Stop request, before EOS can deliver
   further buffers and encoder drain consumes additional time. */
static gboolean fresh_last_interval(SxcCameraRun *run, GstClockTime stop_time,
                                    guint max_frame_gap_ms) {
    if (!GST_CLOCK_TIME_IS_VALID(stop_time) || !run->intervals->len) return FALSE;
    SxcInterval last = g_array_index(run->intervals, SxcInterval,
                                     run->intervals->len - 1);
    return last.start <= stop_time && last.end >= last.start &&
        (last.end >= stop_time || stop_time - last.end <=
         (GstClockTime)max_frame_gap_ms * GST_MSECOND);
}

/* A paused prefix may still seal after a device stops delivering. Keep that
   truthful prefix, but never call the camera Complete after a long stalled
   resume. Raw frames continue updating last_seen while the writer is gated. */
static gboolean raw_stream_fresh(SxcCameraRun *run, GstClockTime at, guint gap_ms) {
    return GST_CLOCK_TIME_IS_VALID(at) && run->has_seen && run->last_seen <= at &&
        at - run->last_seen <= (guint64)gap_ms * GST_MSECOND;
}

/* On failure the caller must retain this pointer; no callback/userdata is released. */
int sxc_linux_camera_stop(SxcCameraRun *run, guint timeout_ms, guint max_frame_gap_ms,
                          guint64 terminal_mono) {
    if (!run || run->stopped) return -1;
    g_mutex_lock(&run->mutex);
    GstClockTime stop_time = run->clock ? gst_clock_get_time(run->clock) : GST_CLOCK_TIME_NONE;
    GstClockTime freshness_at = stop_time;
    gboolean exact_cut = run->gate && terminal_mono != G_MAXUINT64;
    if (exact_cut && (!camera_clock_map(terminal_mono, run->mono_anchor,
                                        run->gst_anchor, &freshness_at) ||
                      !GST_CLOCK_TIME_IS_VALID(stop_time) || freshness_at > stop_time))
        run->bad = TRUE;
    gboolean fresh_at_stop = (run->gate && run->has_seen && !run->intervals->len) ||
        fresh_last_interval(run, run->has_pause ? run->pause_start : freshness_at, max_frame_gap_ms);
    run->stream_stale = run->gate && !(
        exact_cut && run->last_seen > freshness_at ? TRUE :
        raw_stream_fresh(run, freshness_at, max_frame_gap_ms));
    g_mutex_unlock(&run->mutex);
    GstBus *bus = gst_element_get_bus(run->pipeline);
    gboolean sent = gst_element_send_event(run->pipeline, gst_event_new_eos());
    GstMessage *message = sent ? gst_bus_timed_pop_filtered(bus,
        (GstClockTime)timeout_ms * GST_MSECOND, GST_MESSAGE_ERROR | GST_MESSAGE_EOS) : NULL;
    gboolean eos = message && GST_MESSAGE_TYPE(message) == GST_MESSAGE_EOS;
    bus_diagnosis(run, message);
    if (message) gst_message_unref(message);
    gst_object_unref(bus);
    if (gst_element_set_state(run->pipeline, GST_STATE_NULL) == GST_STATE_CHANGE_FAILURE)
        return -1;
    run->stopped = TRUE;
    if (run->pad && run->probe_id) { gst_pad_remove_probe(run->pad, run->probe_id); run->probe_id = 0; }
    if (run->encoded_pad && run->encoded_probe_id) {
        gst_pad_remove_probe(run->encoded_pad, run->encoded_probe_id);
        run->encoded_probe_id = 0;
    }
    if (run->source) g_signal_handlers_disconnect_by_data(run->source, run);
    g_mutex_lock(&run->mutex);
    gboolean valid = run->opened && !run->bad && fresh_at_stop;
    g_mutex_unlock(&run->mutex);
    return eos && valid ? 0 : -1;
}

int sxc_linux_camera_retired(SxcCameraRun *run) { return run && run->stopped; }
int sxc_linux_camera_stream_stale(SxcCameraRun *run) { return run && run->stream_stale; }

const char *sxc_linux_camera_diagnosis(SxcCameraRun *run) {
    return run ? run->diagnosis : "";
}

void sxc_linux_camera_free(SxcCameraRun *run) {
    if (run && run->stopped) release_run(run);
}

#include "linux_camera_native_queries.h"
