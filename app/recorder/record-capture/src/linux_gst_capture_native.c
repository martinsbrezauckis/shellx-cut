/* Continuous Linux screen capture with splitmuxsink fragments and memory-only preview. */
#define _POSIX_C_SOURCE 200809L
#include "linux_gst_region_native.h"
#include <glib-object.h>
#include <gst/gst.h>
#include <gst/gstsystemclock.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#if !GST_CHECK_VERSION(1, 24, 0)
#error "Linux screen capture needs GStreamer development headers >= 1.24"
#endif

/* Threading rule: every sxc_linux_gst_* function is called from the one blocking
 * thread that started the run (the Rust handle is not Send); callbacks run on
 * GStreamer's threads and touch only `mutex`-guarded fields. */

/* Test only: the synthetic run that is live now, so a rig can change what its
 * source shows at a chosen moment (a flash for the alignment rig). */
static GMutex sxc_test_current_mutex;
static struct SxcGstRunStruct *sxc_test_current_run;
static volatile gint sxc_live_runs_count;

typedef int (*SxcGstFormatLocationFn)(void *user_data, guint fragment_id,
                                      char *out_path, gsize out_cap);
typedef void (*SxcGstPreviewFn)(void *user_data, const guint8 *bytes, gsize len);
typedef void (*SxcGstFirstBufferFn)(void *user_data);
typedef int (*SxcGstAdmitFn)(void *user_data);
typedef void (*SxcGstFragmentClosedFn)(void *user_data, guint fragment_id,
                                       const char *location, guint64 offset_ns,
                                       guint64 duration_ns);

typedef struct SxcGstRunStruct {
    GstElement *pipeline;
    GstElement *source;
    GstElement *tee;
    GstElement *encoder;
    GstElement *splitmux;
    GstElement *preview_caps;
    GstPad *tee_sink_pad;
    gboolean region_enabled;
    GstPad *preview_src_pad;
    gulong first_probe_id;
    gulong admit_probe_id;
    SxcGstAdmitFn on_admit;
    gulong preview_probe_id;
    gulong format_location_id;
    gulong size_probe_id;
    GstClock *clock;
    GMutex mutex;
    void *user_data;
    SxcGstFormatLocationFn on_format_location;
    SxcGstPreviewFn on_preview;
    SxcGstFirstBufferFn on_first_buffer;
    gboolean first_buffer_seen;
    gboolean location_error;
    gboolean eos_seen;
    gboolean error_seen;
    gboolean stopped;
    gboolean tracked_live;
    guint64 next_split_ns;
    /* The picture size negotiated at the tee, and what a later change said. */
    gint width;
    gint height;
    gboolean size_changed;

    /* Every fragment path handed to splitmuxsink, so a fragment message of a
     * GStreamer that does not name the fragment id (older than 1.26) can be
     * matched by its location. Guarded by `mutex`. */
    GArray *fragments;
    char diagnosis[512];
} SxcGstRun;

/* The closed fragment's duration is not known: GStreamer older than 1.26 does
 * not report it, and the last fragment of a take has no successor whose start
 * would give it. The caller takes the end from the stop clock. */
#define SXC_DURATION_UNKNOWN G_MAXUINT64
/* A running time with the top bit set is GStreamer's "none". */
#define SXC_TIME_VALID(t) ((t) < G_MAXINT64)

typedef struct {
    guint id;
    char *location;
    guint64 start_ns;
    gboolean has_start;
} SxcFragmentInfo;

static void record_diagnosis(SxcGstRun *run, const char *message) {
    if (!run || !message || !message[0]) return;
    g_mutex_lock(&run->mutex);
    if (run->diagnosis[0] == '\0') {
        g_strlcpy(run->diagnosis, message, sizeof(run->diagnosis));
    }
    g_mutex_unlock(&run->mutex);
}

static void bus_diagnosis(SxcGstRun *run, GstMessage *message) {
    if (!message || GST_MESSAGE_TYPE(message) != GST_MESSAGE_ERROR) return;
    GError *error = NULL;
    gchar *debug = NULL;
    gst_message_parse_error(message, &error, &debug);
    if (error && error->message) {
        record_diagnosis(run, error->message);
    }
    g_clear_error(&error);
    g_free(debug);
}

static SxcFragmentInfo *fragment_by_id(SxcGstRun *run, guint id) {
    if (!run->fragments) return NULL;
    for (guint i = 0; i < run->fragments->len; ++i) {
        SxcFragmentInfo *info = &g_array_index(run->fragments, SxcFragmentInfo, i);
        if (info->id == id) return info;
    }
    return NULL;
}

static SxcFragmentInfo *fragment_by_location(SxcGstRun *run, const char *location) {
    if (!run->fragments || !location) return NULL;
    for (guint i = 0; i < run->fragments->len; ++i) {
        SxcFragmentInfo *info = &g_array_index(run->fragments, SxcFragmentInfo, i);
        if (info->location && strcmp(info->location, location) == 0) return info;
    }
    return NULL;
}

/* Remember the path handed to splitmuxsink for `id`. */
static void note_fragment_location(SxcGstRun *run, guint id, const char *path) {
    g_mutex_lock(&run->mutex);
    if (!run->fragments) run->fragments = g_array_new(FALSE, TRUE, sizeof(SxcFragmentInfo));
    SxcFragmentInfo info = {id, g_strdup(path), 0, FALSE};
    g_array_append_val(run->fragments, info);
    g_mutex_unlock(&run->mutex);
}

/* splitmuxsink-fragment-opened: its running time is the fragment's start. */
static void handle_fragment_opened(SxcGstRun *run, const GstStructure *s) {
    const gchar *location = gst_structure_get_string(s, "location");
    guint64 running = 0;
    if (!location || !gst_structure_get_uint64(s, "running-time", &running) ||
        !SXC_TIME_VALID(running)) {
        return;
    }
    g_mutex_lock(&run->mutex);
    SxcFragmentInfo *info = fragment_by_location(run, location);
    if (info && !info->has_start) {
        info->start_ns = running;
        info->has_start = TRUE;
    }
    g_mutex_unlock(&run->mutex);
}

/* Read a splitmuxsink-fragment-closed message from any supported GStreamer.
 * 1.26 and newer name the fragment and give its offset and duration; 1.24 gives
 * only the location and a running time, so the id comes from the location we
 * handed out, the offset from the fragment-opened message, and the duration
 * from the next fragment's start (unknown for the last one). A message that
 * cannot be read this way fails with the reason in `why`. */
static gboolean parse_fragment_closed(SxcGstRun *run, const GstStructure *s,
                                      guint *id_out, guint64 *offset_out,
                                      guint64 *duration_out, char *why,
                                      gsize why_cap) {
    const gchar *location = gst_structure_get_string(s, "location");
    guint id = 0;
    gboolean have_id = gst_structure_get_uint(s, "fragment-id", &id);
    gboolean ok = FALSE;
    g_mutex_lock(&run->mutex);
    SxcFragmentInfo *info = location ? fragment_by_location(run, location) : NULL;
    if (!have_id) {
        if (!info) {
            g_snprintf(why, why_cap,
                       "the message names no fragment: it has no fragment-id and its "
                       "location '%s' is not one this recording handed out",
                       location ? location : "(none)");
            goto done;
        }
        id = info->id;
    }
    if (!info) info = fragment_by_id(run, id);

    guint64 offset = 0;
    if (!gst_structure_get_uint64(s, "fragment-offset", &offset)) {
        if (info && info->has_start) {
            offset = info->start_ns;
        } else if (id == 0) {
            offset = 0; /* the take is timed relative to its first fragment */
        } else {
            g_snprintf(why, why_cap,
                       "fragment %u has no fragment-offset and no start time was seen "
                       "for it", id);
            goto done;
        }
    }
    guint64 duration = 0;
    if (!gst_structure_get_uint64(s, "fragment-duration", &duration)) {
        /* GStreamer 1.24: the closed message's running time is the moment the
         * fragment ended (it equals the next fragment's start). */
        guint64 ended = 0;
        SxcFragmentInfo *next = fragment_by_id(run, id + 1);
        if (gst_structure_get_uint64(s, "running-time", &ended) &&
            SXC_TIME_VALID(ended) && ended >= offset) {
            duration = ended - offset;
        } else if (next && next->has_start && next->start_ns >= offset) {
            duration = next->start_ns - offset;
        } else {
            duration = SXC_DURATION_UNKNOWN;
        }
    }
    *id_out = id;
    *offset_out = offset;
    *duration_out = duration;
    ok = TRUE;
done:
    g_mutex_unlock(&run->mutex);
    return ok;
}

static gchar *on_format_location(GstElement *splitmux, guint fragment_id,
                                 gpointer user_data) {
    (void)splitmux;
    SxcGstRun *run = (SxcGstRun *)user_data;
    char path_buf[4096];
    path_buf[0] = '\0';
    if (!run->on_format_location ||
        run->on_format_location(run->user_data, fragment_id, path_buf,
                                sizeof(path_buf)) != 0 ||
        path_buf[0] == '\0') {
        g_mutex_lock(&run->mutex);
        run->location_error = TRUE;
        if (run->diagnosis[0] == '\0') {
            g_strlcpy(run->diagnosis,
                      "failed to reserve staging path for GStreamer fragment",
                      sizeof(run->diagnosis));
        }
        g_mutex_unlock(&run->mutex);
        return NULL;
    }
    note_fragment_location(run, fragment_id, path_buf);
    return g_strdup(path_buf);
}

static GstPadProbeReturn on_first_buffer(GstPad *pad, GstPadProbeInfo *info,
                                         gpointer user_data) {
    (void)pad;
    SxcGstRun *run = (SxcGstRun *)user_data;
    if (!(GST_PAD_PROBE_INFO_TYPE(info) & GST_PAD_PROBE_TYPE_BUFFER)) {
        return GST_PAD_PROBE_OK;
    }
    g_mutex_lock(&run->mutex);
    gboolean notify = !run->first_buffer_seen;
    run->first_buffer_seen = TRUE;
    run->first_probe_id = 0;
    g_mutex_unlock(&run->mutex);
    if (notify && run->on_first_buffer) {
        run->on_first_buffer(run->user_data);
    }
    return GST_PAD_PROBE_REMOVE;
}

/* The Stop press closes the take before the poll loop sends end-of-stream. A
 * picture arriving in between is dropped here, ahead of the encoder, the
 * preview and the first-picture signal. */
static GstPadProbeReturn on_admit_buffer(GstPad *pad, GstPadProbeInfo *info,
                                         gpointer user_data) {
    (void)pad;
    (void)info;
    SxcGstRun *run = (SxcGstRun *)user_data;
    return run->on_admit(run->user_data) ? GST_PAD_PROBE_OK
                                         : GST_PAD_PROBE_DROP;
}

static GstPadProbeReturn on_preview_buffer(GstPad *pad, GstPadProbeInfo *info,
                                           gpointer user_data) {
    (void)pad;
    SxcGstRun *run = (SxcGstRun *)user_data;
    if (!(GST_PAD_PROBE_INFO_TYPE(info) & GST_PAD_PROBE_TYPE_BUFFER)) {
        return GST_PAD_PROBE_OK;
    }
    GstBuffer *buf = GST_PAD_PROBE_INFO_BUFFER(info);
    if (!buf || !run->on_preview) {
        return GST_PAD_PROBE_OK;
    }
    GstMapInfo map;
    if (gst_buffer_map(buf, &map, GST_MAP_READ)) {
        run->on_preview(run->user_data, map.data, map.size);
        gst_buffer_unmap(buf, &map);
    }
    return GST_PAD_PROBE_OK;
}

/* The shared screen can change size mid-take (a display mode change, a
 * rotation, a hot-plug). The encoder and mp4mux cannot take new caps inside one
 * fragment and would fail the whole pipeline, so the change is caught at the
 * tee: from then on nothing more reaches the encoder, the poll reports it, and
 * the capture closes the fragment with an end of stream. */
static GstPadProbeReturn on_size_probe(GstPad *pad, GstPadProbeInfo *info,
                                       gpointer user_data) {
    (void)pad;
    SxcGstRun *run = (SxcGstRun *)user_data;
    if (GST_PAD_PROBE_INFO_TYPE(info) & GST_PAD_PROBE_TYPE_BUFFER) {
        g_mutex_lock(&run->mutex);
        gboolean changed = run->size_changed;
        g_mutex_unlock(&run->mutex);
        return changed ? GST_PAD_PROBE_DROP : GST_PAD_PROBE_OK;
    }
    GstEvent *event = GST_PAD_PROBE_INFO_EVENT(info);
    if (!event || GST_EVENT_TYPE(event) != GST_EVENT_CAPS) return GST_PAD_PROBE_OK;
    GstCaps *caps = NULL;
    gst_event_parse_caps(event, &caps);
    const GstStructure *s = caps ? gst_caps_get_structure(caps, 0) : NULL;
    gint w = 0, h = 0;
    if (!s || !gst_structure_get_int(s, "width", &w) ||
        !gst_structure_get_int(s, "height", &h)) {
        return GST_PAD_PROBE_OK;
    }
    GstPadProbeReturn verdict = GST_PAD_PROBE_OK;
    g_mutex_lock(&run->mutex);
    if (run->width == 0) {
        run->width = w;
        run->height = h;
    } else if ((w != run->width || h != run->height) && !run->size_changed) {
        run->size_changed = TRUE;
        verdict = GST_PAD_PROBE_DROP;
    } else if (run->size_changed) {
        verdict = GST_PAD_PROBE_DROP;
    }
    g_mutex_unlock(&run->mutex);
    return verdict;
}

static void detach_probes_and_signals(SxcGstRun *run) {
    g_mutex_lock(&run->mutex);
    gulong first_id = run->first_probe_id;
    gulong preview_id = run->preview_probe_id;
    gulong loc_id = run->format_location_id;
    gulong size_id = run->size_probe_id;
    gulong admit_id = run->admit_probe_id;
    run->admit_probe_id = 0;
    run->size_probe_id = 0;
    run->first_probe_id = 0;
    run->preview_probe_id = 0;
    run->format_location_id = 0;
    g_mutex_unlock(&run->mutex);
    if (run->tee_sink_pad && first_id) {
        gst_pad_remove_probe(run->tee_sink_pad, first_id);
    }
    if (run->tee_sink_pad && admit_id) {
        gst_pad_remove_probe(run->tee_sink_pad, admit_id);
    }
    if (run->preview_src_pad && preview_id) {
        gst_pad_remove_probe(run->preview_src_pad, preview_id);
    }
    if (run->tee_sink_pad && size_id) {
        gst_pad_remove_probe(run->tee_sink_pad, size_id);
    }
    if (run->splitmux && loc_id) {
        g_signal_handler_disconnect(run->splitmux, loc_id);
    }
}

static void release_run(SxcGstRun *run) {
    if (!run) return;
    g_mutex_lock(&sxc_test_current_mutex);
    if (sxc_test_current_run == run) sxc_test_current_run = NULL;
    g_mutex_unlock(&sxc_test_current_mutex);
    detach_probes_and_signals(run);
    if (run->tee_sink_pad) gst_object_unref(run->tee_sink_pad);
    if (run->preview_src_pad) gst_object_unref(run->preview_src_pad);
    if (run->pipeline) gst_object_unref(run->pipeline);
    if (run->clock) gst_object_unref(run->clock);
    if (run->tracked_live) {
        g_atomic_int_add(&sxc_live_runs_count, -1);
        run->tracked_live = FALSE;
    }
    if (run->fragments) {
        for (guint i = 0; i < run->fragments->len; ++i) {
            g_free(g_array_index(run->fragments, SxcFragmentInfo, i).location);
        }
        g_array_free(run->fragments, TRUE);
    }
    g_mutex_clear(&run->mutex);
    g_free(run);
}

/* ---- Bounded state changes -------------------------------------------------
 *
 * gst_element_set_state() can block without limit: a pipewiresrc whose portal
 * stream never delivers waits inside READY->PAUSED, and a stuck element can
 * hold the NULL transition too. The capture runs inside the engine's process,
 * so the caller must never wait on it unconditionally. Each state change runs
 * on its own short-lived thread; the caller waits for it with a deadline (and,
 * for the start, the stop flag). When the caller gives up, the thread OWNS the
 * pipeline: once the stuck call finally returns it takes the pipeline to NULL
 * and frees it. If it never returns, that one thread stays stranded (named
 * cut-gst-state-change, logged on stderr) and nothing else in the engine waits
 * on it. After a give-up the caller must not touch the run again.
 */
typedef struct {
    SxcGstRun *run;
    GstState target;
    GMutex mutex;
    GCond cond;
    gint refs;
    gboolean done;
    gboolean abandoned;
    GstStateChangeReturn result;
} SxcGstStateJob;

/* Test hook: delay (ms) injected before the real set_state call, [0] for the
 * start to PLAYING, [1] for the stop to NULL. Always 0 in production. */
static volatile gint sxc_test_state_delay_ms[2];
static volatile gint sxc_test_refuse_play;
static volatile gint sxc_test_refuse_null;

void sxc_linux_gst_test_refuse_play(int refuse) {
    g_atomic_int_set(&sxc_test_refuse_play, refuse);
}

void sxc_linux_gst_test_refuse_null(int refuse) {
    g_atomic_int_set(&sxc_test_refuse_null, refuse);
}

int sxc_linux_gst_test_live_runs(void) {
    return g_atomic_int_get(&sxc_live_runs_count);
}

static GstStateChangeReturn set_pipeline_state(GstElement *pipeline,
                                              GstState target) {
    if (target == GST_STATE_PLAYING && g_atomic_int_get(&sxc_test_refuse_play)) {
        return GST_STATE_CHANGE_FAILURE;
    }
    GstStateChangeReturn ret = gst_element_set_state(pipeline, target);
    if (target == GST_STATE_NULL && g_atomic_int_get(&sxc_test_refuse_null)) {
        return GST_STATE_CHANGE_FAILURE;
    }
    return ret;
}

static volatile gint sxc_stranded_released_count;

void sxc_linux_gst_test_set_state_delay(int to_null, guint ms) {
    g_atomic_int_set(&sxc_test_state_delay_ms[to_null ? 1 : 0], (gint)ms);
}

int sxc_linux_gst_test_stranded_released(void) {
    return g_atomic_int_get(&sxc_stranded_released_count);
}

static void state_job_unref(SxcGstStateJob *job) {
    if (g_atomic_int_dec_and_test(&job->refs)) {
        g_mutex_clear(&job->mutex);
        g_cond_clear(&job->cond);
        g_free(job);
    }
}

static gpointer state_job_thread(gpointer data) {
    SxcGstStateJob *job = (SxcGstStateJob *)data;
    SxcGstRun *run = job->run;
    gint delay = g_atomic_int_get(&sxc_test_state_delay_ms[job->target == GST_STATE_NULL ? 1 : 0]);
    if (delay > 0) g_usleep((gulong)delay * 1000);
    GstStateChangeReturn ret = set_pipeline_state(run->pipeline, job->target);
    g_mutex_lock(&job->mutex);
    job->result = ret;
    job->done = TRUE;
    gboolean abandoned = job->abandoned;
    g_cond_signal(&job->cond);
    g_mutex_unlock(&job->mutex);
    if (abandoned) {
        GstStateChangeReturn null_ret =
            job->target == GST_STATE_NULL
                ? ret
                : set_pipeline_state(run->pipeline, GST_STATE_NULL);
        if (null_ret != GST_STATE_CHANGE_FAILURE) {
            run->stopped = TRUE;
            release_run(run);
            g_atomic_int_inc(&sxc_stranded_released_count);
        }
    }
    state_job_unref(job);
    return NULL;
}

/* 0 done, -1 the state change failed, -2 deadline passed, -3 the stop flag was
 * raised first (only watched when `stop_flag` is not NULL). On -2 and -3 the
 * run belongs to the state-change thread. */
static int run_state_change(SxcGstRun *run, GstState target, guint timeout_ms,
                            const guint8 *stop_flag) {
    SxcGstStateJob *job = g_new0(SxcGstStateJob, 1);
    g_mutex_init(&job->mutex);
    g_cond_init(&job->cond);
    job->run = run;
    job->target = target;
    job->refs = 2;
    GThread *thread = g_thread_try_new("cut-gst-state-change", state_job_thread,
                                       job, NULL);
    if (!thread) {
        job->refs = 1;
        state_job_unref(job);
        record_diagnosis(run, "could not start the GStreamer state-change thread");
        return -1;
    }
    g_thread_unref(thread);

    gint64 deadline = g_get_monotonic_time() + (gint64)timeout_ms * 1000;
    int outcome = 0;
    g_mutex_lock(&job->mutex);
    while (!job->done) {
        if (stop_flag && __atomic_load_n(stop_flag, __ATOMIC_ACQUIRE)) {
            outcome = -3;
            break;
        }
        gint64 now = g_get_monotonic_time();
        if (now >= deadline) {
            outcome = -2;
            break;
        }
        gint64 until = now + 20000;
        if (until > deadline) until = deadline;
        g_cond_wait_until(&job->cond, &job->mutex, until);
    }
    if (!job->done) {
        job->abandoned = TRUE;
    } else if (job->result == GST_STATE_CHANGE_FAILURE) {
        outcome = -1;
    }
    g_mutex_unlock(&job->mutex);
    state_job_unref(job);
    return outcome;
}

const char *sxc_linux_gst_missing_plugin(int require_pipewire) {
    if (!gst_init_check(NULL, NULL, NULL)) return "GStreamer initialization";
    const char *src = require_pipewire ? "pipewiresrc" : "videotestsrc";
    const char *names[] = {
        src,         "videoconvert", "tee",       "queue",
        "x264enc",   "mp4mux",       "splitmuxsink", "videorate",
        "videoscale","capsfilter",   "fakesink",
    };
    for (guint i = 0; i < G_N_ELEMENTS(names); ++i) {
        GstElementFactory *factory = gst_element_factory_find(names[i]);
        if (!factory) return names[i];
        /* A registry entry alone is not proof the plugin can load. This loads
         * only the named factory, never a source or camera device. */
        GstPluginFeature *loaded = gst_plugin_feature_load(GST_PLUGIN_FEATURE(factory));
        gst_object_unref(factory);
        if (!loaded) return names[i];
        gst_object_unref(loaded);
    }
    return NULL;
}

/* A property the element class does not have makes g_object_set print a
 * warning and silently skip the rest of its list. Name the first missing one
 * instead, so the take fails with a sentence. */
static gboolean require_props(SxcGstRun *run, GObject *object,
                              const char *const *names) {
    for (guint i = 0; names[i]; ++i) {
        if (!g_object_class_find_property(G_OBJECT_GET_CLASS(object), names[i])) {
            char text[256];
            gchar *version = gst_version_string();
            g_snprintf(text, sizeof(text),
                       "the %s element of this system has no '%s' property (%s is "
                       "too old or different from what screen recording needs)",
                       G_OBJECT_TYPE_NAME(object), names[i], version);
            g_free(version);
            record_diagnosis(run, text);
            return FALSE;
        }
    }
    return TRUE;
}

/* Test hook: run one fragment-closed message through the parser without a
 * pipeline. `variant` selects what GStreamer sent (see linux_gst_capture_tests).
 * Returns 1 when the message was understood, 0 when it was refused. */
int sxc_linux_gst_test_closed_message(int variant, guint *id, guint64 *offset,
                                      guint64 *duration, char *why, gsize why_cap) {
    gst_init_check(NULL, NULL, NULL);
    SxcGstRun *run = g_new0(SxcGstRun, 1);
    g_mutex_init(&run->mutex);
    if (why_cap) why[0] = '\0';
    int result = 0;
    GstStructure *closed = NULL;
    if (variant != 2) {
        note_fragment_location(run, 0, "/take/a.mp4");
        note_fragment_location(run, 1, "/take/b.mp4");
        GstStructure *o0 = gst_structure_new("splitmuxsink-fragment-opened",
                                             "location", G_TYPE_STRING, "/take/a.mp4",
                                             "running-time", GST_TYPE_CLOCK_TIME,
                                             (guint64)100, NULL);
        handle_fragment_opened(run, o0);
        gst_structure_free(o0);
        if (variant != 5) {
            GstStructure *o1 = gst_structure_new(
                "splitmuxsink-fragment-opened", "location", G_TYPE_STRING,
                "/take/b.mp4", "running-time", GST_TYPE_CLOCK_TIME,
                (guint64)15100, NULL);
            handle_fragment_opened(run, o1);
            gst_structure_free(o1);
        }
    }
    switch (variant) {
        case 0: /* GStreamer 1.24: the first of two fragments */
            closed = gst_structure_new("splitmuxsink-fragment-closed", "location",
                                       G_TYPE_STRING, "/take/a.mp4", "running-time",
                                       GST_TYPE_CLOCK_TIME, (guint64)15099, NULL);
            break;
        case 1: /* GStreamer 1.24: the last fragment, no successor */
            closed = gst_structure_new("splitmuxsink-fragment-closed", "location",
                                       G_TYPE_STRING, "/take/b.mp4", "running-time",
                                       GST_TYPE_CLOCK_TIME, (guint64)20000, NULL);
            break;
        case 6: /* a message with a location but no usable time at all */
            closed = gst_structure_new("splitmuxsink-fragment-closed", "location",
                                       G_TYPE_STRING, "/take/b.mp4", NULL);
            break;
        case 2: /* GStreamer 1.26 and newer: every field present */
            closed = gst_structure_new(
                "splitmuxsink-fragment-closed", "fragment-id", G_TYPE_UINT, 7u,
                "location", G_TYPE_STRING, "/anywhere.mp4", "running-time",
                GST_TYPE_CLOCK_TIME, (guint64)1, "fragment-offset",
                GST_TYPE_CLOCK_TIME, (guint64)5, "fragment-duration",
                GST_TYPE_CLOCK_TIME, (guint64)9, NULL);
            break;
        case 3: /* no location and no id */
            closed = gst_structure_new("splitmuxsink-fragment-closed", "running-time",
                                       GST_TYPE_CLOCK_TIME, (guint64)1, NULL);
            break;
        case 4: /* a location nobody handed out */
            closed = gst_structure_new("splitmuxsink-fragment-closed", "location",
                                       G_TYPE_STRING, "/elsewhere.mp4", "running-time",
                                       GST_TYPE_CLOCK_TIME, (guint64)1, NULL);
            break;
        case 5: /* 1.24, second fragment, its start was never seen */
            closed = gst_structure_new("splitmuxsink-fragment-closed", "location",
                                       G_TYPE_STRING, "/take/b.mp4", "running-time",
                                       GST_TYPE_CLOCK_TIME, (guint64)20000, NULL);
            break;
        default:
            break;
    }
    if (closed) {
        result = parse_fragment_closed(run, closed, id, offset, duration, why, why_cap);
        gst_structure_free(closed);
    }
    release_run(run);
    return result;
}

/* Test hook: ask a real element for a property it does not have; copies the
 * diagnosis the capture would report. Returns 1 when the property was refused. */
int sxc_linux_gst_test_missing_property(char *why, gsize why_cap) {
    gst_init_check(NULL, NULL, NULL);
    SxcGstRun *run = g_new0(SxcGstRun, 1);
    g_mutex_init(&run->mutex);
    GstElement *element = gst_element_factory_make("identity", NULL);
    static const char *const names[] = {"silent", "no-such-property", NULL};
    int refused = element && !require_props(run, G_OBJECT(element), names);
    if (why_cap) g_strlcpy(why, run->diagnosis, why_cap);
    if (element) gst_object_unref(element);
    release_run(run);
    return refused;
}

/* Test hook: set a property of the live synthetic source (value parsed the way
 * gst-launch parses it). Returns 1 when a synthetic run was live. */
int sxc_linux_gst_test_set_source_arg(const char *name, const char *value) {
    int done = 0;
    g_mutex_lock(&sxc_test_current_mutex);
    if (sxc_test_current_run && sxc_test_current_run->source) {
        gst_util_set_object_arg(G_OBJECT(sxc_test_current_run->source), name, value);
        done = 1;
    }
    g_mutex_unlock(&sxc_test_current_mutex);
    return done;
}

/* Test hook: post an error on the live synthetic run's bus, as a failing
 * element would. Returns 1 when a synthetic run was live. */
int sxc_linux_gst_test_post_error(const char *text) {
    int done = 0;
    g_mutex_lock(&sxc_test_current_mutex);
    if (sxc_test_current_run && sxc_test_current_run->pipeline) {
        GError *error = g_error_new_literal(GST_CORE_ERROR, GST_CORE_ERROR_FAILED, text);
        gst_element_post_message(
            sxc_test_current_run->pipeline,
            gst_message_new_error(GST_OBJECT(sxc_test_current_run->source), error,
                                  "test"));
        g_error_free(error);
        done = 1;
    }
    g_mutex_unlock(&sxc_test_current_mutex);
    return done;
}

/* Test hook: change the live synthetic picture's size mid-take, as a display
 * mode change does. Returns 1 when the size was handed to the source. */
int sxc_linux_gst_test_resize(int width, int height) {
    int done = 0;
    g_mutex_lock(&sxc_test_current_mutex);
    if (sxc_test_current_run && sxc_test_current_run->pipeline) {
        GstElement *filter = gst_bin_get_by_name(
            GST_BIN(sxc_test_current_run->pipeline), "test-source-caps");
        if (filter) {
            GstCaps *caps = gst_caps_new_simple("video/x-raw", "width", G_TYPE_INT, width,
                                                "height", G_TYPE_INT, height, NULL);
            g_object_set(filter, "caps", caps, NULL);
            gst_caps_unref(caps);
            gst_object_unref(filter);
            done = 1;
        }
    }
    g_mutex_unlock(&sxc_test_current_mutex);
    return done;
}

/* The running GStreamer's version, for the start-up check. */
void sxc_linux_gst_version(guint *major, guint *minor, guint *micro) {
    guint nano = 0;
    gst_version(major, minor, micro, &nano);
}

SxcGstRun *sxc_linux_gst_start(
    gint pipewire_fd, guint32 node, const char *test_caps,
    const char *test_props, guint64 max_fragment_ns,
    const SxcGstRegion *region, guint64 source_serial,
    SxcGstRegionIsLive is_live, void *live_context, void *user_data,
    SxcGstFormatLocationFn on_loc, SxcGstPreviewFn on_prev,
    SxcGstFirstBufferFn on_first, SxcGstAdmitFn on_admit, char *reason,
    guint reason_size,
    int *left_alive) {
    if (left_alive) *left_alive = 0;
    if (reason && reason_size) reason[0] = '\0';
    if (region && (!source_serial || !is_live)) {
        if (reason && reason_size) {
            g_strlcpy(reason, "The shared display has no stable source serial or live guard. Choose the area again.", reason_size);
        }
        return NULL;
    }
    if (!gst_init_check(NULL, NULL, NULL)) {
        if (reason && reason_size) {
            g_strlcpy(reason, "GStreamer initialization failed", reason_size);
        }
        return NULL;
    }

    SxcGstRun *run = g_new0(SxcGstRun, 1);
    run->tracked_live = TRUE;
    g_atomic_int_inc(&sxc_live_runs_count);
    gboolean keep_alive = FALSE;
    g_mutex_init(&run->mutex);
    run->user_data = user_data;
    run->region_enabled = region != NULL;
    run->on_format_location = on_loc;
    run->on_preview = on_prev;
    run->on_first_buffer = on_first;

    run->pipeline = gst_pipeline_new("cut-screen-gst");
    run->source = gst_element_factory_make(
        pipewire_fd >= 0 ? "pipewiresrc" : "videotestsrc", "screen-source");
    GstElement *src_caps = (test_caps && test_caps[0])
                               ? gst_element_factory_make("capsfilter", "test-source-caps")
                               : NULL;
    GstElement *src_conv = gst_element_factory_make("videoconvert", NULL);
    GError *crop_error = NULL;
    GstElement *region_bin = region ? sxc_linux_gst_region_new(region, is_live, live_context, &crop_error) : NULL;
    run->tee = gst_element_factory_make("tee", "screen_frames");
    GstElement *enc_queue = gst_element_factory_make("queue", NULL);
    run->encoder = gst_element_factory_make("x264enc", NULL);
    run->splitmux = gst_element_factory_make("splitmuxsink", NULL);
    GstElement *prev_queue = gst_element_factory_make("queue", NULL);
    GstElement *prev_rate = gst_element_factory_make("videorate", NULL);
    GstElement *prev_scale = gst_element_factory_make("videoscale", NULL);
    GstElement *prev_conv = gst_element_factory_make("videoconvert", NULL);
    run->preview_caps = gst_element_factory_make("capsfilter", NULL);
    GstElement *prev_sink = gst_element_factory_make("fakesink", NULL);

    gboolean need_src_caps = (test_caps && test_caps[0]);
    if (!run->pipeline || !run->source || (need_src_caps && !src_caps) ||
        !src_conv || (region && !region_bin) || !run->tee || !enc_queue || !run->encoder ||
        !run->splitmux || !prev_queue || !prev_rate || !prev_scale ||
        !prev_conv || !run->preview_caps || !prev_sink) {
        record_diagnosis(run, crop_error ? crop_error->message :
                              "required GStreamer element is missing");
        g_clear_error(&crop_error);
        if (run->source) gst_object_unref(run->source);
        if (src_caps) gst_object_unref(src_caps);
        if (src_conv) gst_object_unref(src_conv);
        if (region_bin) gst_object_unref(region_bin);
        if (run->tee) gst_object_unref(run->tee);
        if (enc_queue) gst_object_unref(enc_queue);
        if (run->encoder) gst_object_unref(run->encoder);
        if (run->splitmux) gst_object_unref(run->splitmux);
        if (prev_queue) gst_object_unref(prev_queue);
        if (prev_rate) gst_object_unref(prev_rate);
        if (prev_scale) gst_object_unref(prev_scale);
        if (prev_conv) gst_object_unref(prev_conv);
        if (run->preview_caps) gst_object_unref(run->preview_caps);
        if (prev_sink) gst_object_unref(prev_sink);
        goto fail_unlinked;
    }

    g_clear_error(&crop_error);
    gst_bin_add_many(GST_BIN(run->pipeline), run->source, src_conv, run->tee,
                     enc_queue, run->encoder, run->splitmux, prev_queue,
                     prev_rate, prev_scale, prev_conv, run->preview_caps,
                     prev_sink, NULL);
    if (src_caps) {
        gst_bin_add(GST_BIN(run->pipeline), src_caps);
    }
    if (region_bin) gst_bin_add(GST_BIN(run->pipeline), region_bin);

    static const char *const pipewire_props[] = {"fd", "path", NULL};
    static const char *const serial_pipewire_props[] = {"fd", "target-object", "stream-properties", NULL};
    static const char *const test_source_props[] = {"is-live", NULL};
    static const char *const encoder_props[] = {
        "speed-preset", "tune", "bframes", "key-int-max", "option-string", NULL};
    static const char *const splitmux_props[] = {
        "muxer-factory", "async-finalize", "send-keyframe-requests",
        "max-size-time", NULL};
    static const char *const queue_props[] = {"leaky", "max-size-buffers", NULL};
    static const char *const rate_props[] = {"drop-only", NULL};
    static const char *const caps_props[] = {"caps", NULL};
    static const char *const sink_props[] = {"sync", NULL};
    if (region && pipewire_fd >= 0) {
        GParamSpec *target = g_object_class_find_property(
            G_OBJECT_GET_CLASS(run->source), "target-object");
        GParamSpec *stream_properties = g_object_class_find_property(
            G_OBJECT_GET_CLASS(run->source), "stream-properties");
        if (!target || G_PARAM_SPEC_VALUE_TYPE(target) != G_TYPE_STRING ||
            !(target->flags & G_PARAM_WRITABLE) || !stream_properties ||
            G_PARAM_SPEC_VALUE_TYPE(stream_properties) != GST_TYPE_STRUCTURE ||
            !(stream_properties->flags & G_PARAM_WRITABLE)) {
            record_diagnosis(run, "pipewiresrc lacks writable serial target or stream policy properties; Region cannot safely bind this display");
            goto fail_start;
        }
    }
    if (!require_props(run, G_OBJECT(run->source),
                       pipewire_fd >= 0 ? (region ? serial_pipewire_props : pipewire_props) : test_source_props) ||
        !require_props(run, G_OBJECT(run->encoder), encoder_props) ||
        !require_props(run, G_OBJECT(run->splitmux), splitmux_props) ||
        !require_props(run, G_OBJECT(prev_queue), queue_props) ||
        !require_props(run, G_OBJECT(prev_rate), rate_props) ||
        !require_props(run, G_OBJECT(run->preview_caps), caps_props) ||
        !require_props(run, G_OBJECT(prev_sink), sink_props) ||
        (src_caps && !require_props(run, G_OBJECT(src_caps), caps_props))) {
        goto fail_start;
    }

    if (pipewire_fd >= 0) {
        char node_buf[32];
        snprintf(node_buf, sizeof(node_buf), "%u", node);
        if (region) {
            char serial_buf[32];
            g_snprintf(serial_buf, sizeof(serial_buf), "%" G_GUINT64_FORMAT, source_serial);
            GstStructure *stream_properties = gst_structure_new(
                "cut-region-stream",
                "node.dont-fallback", G_TYPE_STRING, "true",
                "node.dont-reconnect", G_TYPE_STRING, "true",
                "node.dont-move", G_TYPE_STRING, "true", NULL);
            if (!stream_properties) {
                record_diagnosis(run, "cannot set the PipeWire Region source policy; choose the area again");
                goto fail_start;
            }
            g_object_set(run->source, "fd", pipewire_fd, "target-object", serial_buf,
                         "stream-properties", stream_properties, NULL);
            gst_structure_free(stream_properties);
        } else {
            g_object_set(run->source, "fd", pipewire_fd, "path", node_buf, NULL);
        }
        if (g_object_class_find_property(G_OBJECT_GET_CLASS(run->source),
                                         "keepalive-time")) {
            g_object_set(run->source, "keepalive-time", (gint)1000, NULL);
        }
    } else {
        g_object_set(run->source, "is-live", TRUE, NULL);
        /* Test only: "name=value,name=value" for the synthetic source. */
        if (test_props && test_props[0]) {
            gchar **pairs = g_strsplit(test_props, ",", -1);
            for (guint i = 0; pairs[i]; ++i) {
                gchar *eq = strchr(pairs[i], '=');
                if (!eq) continue;
                *eq = '\0';
                const char *names[] = {pairs[i], NULL};
                if (!require_props(run, G_OBJECT(run->source), names)) {
                    g_strfreev(pairs);
                    goto fail_start;
                }
                gst_util_set_object_arg(G_OBJECT(run->source), pairs[i], eq + 1);
            }
            g_strfreev(pairs);
        }
    }
    if (src_caps) {
        GstCaps *sc = gst_caps_from_string(test_caps);
        if (!sc) {
            record_diagnosis(run, "invalid synthetic source caps");
            goto fail_start;
        }
        g_object_set(src_caps, "caps", sc, NULL);
        gst_caps_unref(sc);
    }

    /* Split only at the explicit splitmuxsink time requests. x264's
     * automatic keyframe interval can emit an IDR around 8 seconds; then
     * splitmuxsink cuts before the following 15-second GOP and leaves only
     * an 8-second recoverable prefix. Use x264's infinite keyframe interval
     * (1 << 30 frames) and disable scene cuts; forced keyframes still split
     * at the requested time, regardless of the source frame rate. */
    g_object_set(run->encoder, "speed-preset", 1 /* ultrafast */,
                 "tune", 0x4 /* zerolatency */, "bframes", (guint)0,
                 "key-int-max", (guint)(1u << 30),
                 "option-string", "scenecut=0", NULL);
    (void)max_fragment_ns;
    /* One explicit clock schedule owns both keyframes and split points.
     * Automatic max-size-time requests would race its completion keyframe. */
    g_object_set(run->splitmux, "muxer-factory", "mp4mux",
                 "async-finalize", TRUE, "send-keyframe-requests", TRUE,
                 "max-size-time", (guint64)0, NULL);
    run->format_location_id = g_signal_connect(
        run->splitmux, "format-location", G_CALLBACK(on_format_location), run);

    g_object_set(prev_queue, "leaky", 2 /* downstream */,
                 "max-size-buffers", (guint)1, NULL);
    g_object_set(prev_rate, "drop-only", TRUE, NULL);
    GstCaps *pc = gst_caps_from_string(
        "video/x-raw,format=BGRA,width=320,height=180,framerate=[0/1,10/1]");
    g_object_set(run->preview_caps, "caps", pc, NULL);
    gst_caps_unref(pc);
    g_object_set(prev_sink, "sync", FALSE, NULL);

    gboolean linked = src_caps
        ? (region_bin
            ? gst_element_link_many(run->source, src_caps, src_conv, region_bin, run->tee, NULL)
            : gst_element_link_many(run->source, src_caps, src_conv, run->tee, NULL))
        : (region_bin
            ? gst_element_link_many(run->source, src_conv, region_bin, run->tee, NULL)
            : gst_element_link_many(run->source, src_conv, run->tee, NULL));
    if (!linked ||
        !gst_element_link_many(run->tee, enc_queue, run->encoder,
                               run->splitmux, NULL) ||
        !gst_element_link_many(run->tee, prev_queue, prev_rate, prev_scale,
                               prev_conv, run->preview_caps, prev_sink, NULL)) {
        record_diagnosis(run, "failed to link GStreamer capture pipeline");
        goto fail_start;
    }

    run->tee_sink_pad = gst_element_get_static_pad(run->tee, "sink");
    run->preview_src_pad = gst_element_get_static_pad(run->preview_caps, "src");
    if (!run->tee_sink_pad || !run->preview_src_pad) {
        record_diagnosis(run, "failed to inspect GStreamer capture pads");
        goto fail_start;
    }
    /* Probes run in the order they were added: admission comes first. */
    run->on_admit = on_admit;
    run->admit_probe_id = gst_pad_add_probe(
        run->tee_sink_pad, GST_PAD_PROBE_TYPE_BUFFER, on_admit_buffer, run,
        NULL);
    run->first_probe_id = gst_pad_add_probe(
        run->tee_sink_pad, GST_PAD_PROBE_TYPE_BUFFER, on_first_buffer, run,
        NULL);
    run->preview_probe_id = gst_pad_add_probe(
        run->preview_src_pad, GST_PAD_PROBE_TYPE_BUFFER, on_preview_buffer, run,
        NULL);
    run->size_probe_id = gst_pad_add_probe(
        run->tee_sink_pad,
        (GstPadProbeType)(GST_PAD_PROBE_TYPE_BUFFER |
                          GST_PAD_PROBE_TYPE_EVENT_DOWNSTREAM),
        on_size_probe, run, NULL);
    if (!run->admit_probe_id || !run->first_probe_id ||
        !run->preview_probe_id || !run->size_probe_id) {
        record_diagnosis(run, "failed to attach GStreamer capture probes");
        goto fail_start;
    }

    run->clock = g_object_new(GST_TYPE_SYSTEM_CLOCK, "clock-type",
                              GST_CLOCK_TYPE_MONOTONIC, NULL);
    if (!run->clock) {
        record_diagnosis(run, "failed to allocate monotonic GStreamer clock");
        goto fail_start;
    }
    gst_pipeline_use_clock(GST_PIPELINE(run->pipeline), run->clock);

    if (pipewire_fd < 0) {
        g_mutex_lock(&sxc_test_current_mutex);
        sxc_test_current_run = run;
        g_mutex_unlock(&sxc_test_current_mutex);
    }
    return run;

fail_start:
    if (run->pipeline &&
        set_pipeline_state(run->pipeline, GST_STATE_NULL) ==
            GST_STATE_CHANGE_FAILURE) {
        keep_alive = TRUE;
    }
fail_unlinked:
    if (reason && reason_size) {
        g_mutex_lock(&run->mutex);
        g_strlcpy(reason, run->diagnosis, reason_size);
        g_mutex_unlock(&run->mutex);
    }
    if (left_alive) *left_alive = keep_alive ? 1 : 0;
    if (!keep_alive) {
        release_run(run);
    }
    return NULL;
}

/* Start the pipeline with a deadline. 0 ok; -1 failed (reason filled); -2 the
 * deadline passed; -3 the stop flag was raised first. On -2 and -3 the run is
 * stranded (see above) and must not be used or freed by the caller. */
int sxc_linux_gst_play(SxcGstRun *run, guint timeout_ms, const guint8 *stop_flag,
                       char *reason, guint reason_size) {
    if (reason && reason_size) reason[0] = '\0';
    if (!run || !run->pipeline) return -1;
    int rc = run_state_change(run, GST_STATE_PLAYING, timeout_ms, stop_flag);
    if (rc != -1) return rc;
    GstBus *bus = gst_element_get_bus(run->pipeline);
    if (bus) {
        GstMessage *msg = gst_bus_pop_filtered(bus, GST_MESSAGE_ERROR);
        bus_diagnosis(run, msg);
        if (msg) gst_message_unref(msg);
        gst_object_unref(bus);
    }
    record_diagnosis(run, "failed to start GStreamer capture pipeline");
    if (reason && reason_size) {
        g_mutex_lock(&run->mutex);
        g_strlcpy(reason, run->diagnosis, reason_size);
        g_mutex_unlock(&run->mutex);
    }
    return -1;
}

/* 0 nothing to report; 1 end of stream; 2 the picture changed size (nothing
 * more reaches the encoder; the caller ends the take with an end of stream);
 * -1 error. With `draining`, errors are recorded but not reported, so the
 * closed-fragment messages that follow them are still read. */
static int poll_impl(SxcGstRun *run, guint timeout_ms,
                     SxcGstFragmentClosedFn on_closed, void *user_data,
                     gboolean draining) {
    if (!run || !run->pipeline) return -1;
    g_mutex_lock(&run->mutex);
    gboolean loc_err = run->location_error;
    gboolean err_seen = run->error_seen;
    gboolean eos_seen = run->eos_seen;
    g_mutex_unlock(&run->mutex);
    if (!draining && (loc_err || err_seen)) return -1;
    if (eos_seen) return 1;

    GstBus *bus = gst_element_get_bus(run->pipeline);
    if (!bus) return -1;

    int result = 0;
    GstMessage *msg = gst_bus_timed_pop(
        bus, (GstClockTime)timeout_ms * GST_MSECOND);
    while (msg) {
        switch (GST_MESSAGE_TYPE(msg)) {
            case GST_MESSAGE_ELEMENT: {
                const GstStructure *s = gst_message_get_structure(msg);
                if (s && gst_structure_has_name(s, "splitmuxsink-fragment-opened")) {
                    handle_fragment_opened(run, s);
                } else if (s &&
                           gst_structure_has_name(s, "splitmuxsink-fragment-closed")) {
                    guint frag_id = 0;
                    guint64 offset_ns = 0;
                    guint64 duration_ns = 0;
                    char why[256];
                    why[0] = '\0';
                    const gchar *location = gst_structure_get_string(s, "location");
                    if (!parse_fragment_closed(run, s, &frag_id, &offset_ns,
                                               &duration_ns, why, sizeof(why))) {
                        char text[512];
                        gchar *version = gst_version_string();
                        g_snprintf(text, sizeof(text),
                                   "%s sent a fragment-closed message this recorder "
                                   "cannot read (%s); the fragments closed so far "
                                   "are kept",
                                   version, why);
                        g_free(version);
                        record_diagnosis(run, text);
                        g_mutex_lock(&run->mutex);
                        run->error_seen = TRUE;
                        g_mutex_unlock(&run->mutex);
                        result = -1;
                    } else if (on_closed) {
                        on_closed(user_data, frag_id, location ? location : "",
                                  offset_ns, duration_ns);
                    }
                }
                break;
            }
            case GST_MESSAGE_EOS:
                g_mutex_lock(&run->mutex);
                run->eos_seen = TRUE;
                g_mutex_unlock(&run->mutex);
                result = 1;
                break;
            case GST_MESSAGE_ERROR:
                bus_diagnosis(run, msg);
                g_mutex_lock(&run->mutex);
                run->error_seen = TRUE;
                g_mutex_unlock(&run->mutex);
                if (!draining) result = -1;
                break;
            default:
                break;
        }
        gst_message_unref(msg);
        if (result != 0) break;
        msg = gst_bus_pop(bus);
    }
    gst_object_unref(bus);

    g_mutex_lock(&run->mutex);
    if (run->location_error && !draining) result = -1;
    if (result == 0 && run->size_changed && !draining) result = 2;
    g_mutex_unlock(&run->mutex);
    return result;
}

int sxc_linux_gst_poll(SxcGstRun *run, guint timeout_ms,
                       SxcGstFragmentClosedFn on_closed, void *user_data) {
    return poll_impl(run, timeout_ms, on_closed, user_data, FALSE);
}

/* Like poll, for the bounded end of stream after an error: reads on through
 * errors so the fragments that still close are delivered. */
int sxc_linux_gst_drain(SxcGstRun *run, guint timeout_ms,
                        SxcGstFragmentClosedFn on_closed, void *user_data) {
    return poll_impl(run, timeout_ms, on_closed, user_data, TRUE);
}

/* The sentence for a size change seen at the tee, copied under the lock; empty
 * when there was none. Returns 1 when a change was seen. */
/* Queue the next exact running-time split. The action signal both records
 * its target and sends an upstream ForceKeyUnit request for that target.
 * A later completion IDR lets splitmux finalize the target GOP. */
int sxc_linux_gst_schedule_next_split(SxcGstRun *run, guint64 interval_ns) {
    if (!run || !run->pipeline || !run->splitmux || interval_ns == 0) return -1;
    if (!g_signal_lookup("split-at-running-time", G_OBJECT_TYPE(run->splitmux)))
        return -1;
    guint64 target = run->next_split_ns;
    if (target == 0) {
        GstClockTime now = gst_element_get_current_running_time(run->pipeline);
        if (!GST_CLOCK_TIME_IS_VALID(now) || now >= G_MAXUINT64 - interval_ns) return -1;
        target = now + interval_ns;
    } else {
        if (target >= G_MAXUINT64 - interval_ns) return -1;
        target += interval_ns;
    }
    g_signal_emit_by_name(run->splitmux, "split-at-running-time", target);
    run->next_split_ns = target;
    return 0;
}

void sxc_linux_gst_request_keyframe(SxcGstRun *run) {
    if (!run || !run->encoder) return;
    GstPad *sink_pad = gst_element_get_static_pad(run->encoder, "sink");
    if (!sink_pad) return;
    GstStructure *s = gst_structure_new("GstForceKeyUnit",
                                        "all-headers", G_TYPE_BOOLEAN, TRUE,
                                        NULL);
    GstEvent *ev = gst_event_new_custom(GST_EVENT_CUSTOM_DOWNSTREAM, s);
    gst_pad_send_event(sink_pad, ev);
    gst_object_unref(sink_pad);
}

int sxc_linux_gst_send_eos(SxcGstRun *run) {
    if (!run || !run->pipeline) return -1;
    return gst_element_send_event(run->pipeline, gst_event_new_eos()) ? 0 : -1;
}

/* A terminal Region can lose its PipeWire producer before pipeline-wide EOS
 * reaches the saved branch. Send EOS at the tee, after the crop/live guard. */
int sxc_linux_gst_send_region_eos(SxcGstRun *run) {
    if (!run || !run->region_enabled || !run->tee_sink_pad) return -1;
    return gst_pad_send_event(run->tee_sink_pad, gst_event_new_eos()) ? 0 : -1;
}

/* Take the pipeline to NULL with a deadline. 0 stopped; -1 failed; -2 the
 * deadline passed (the run is stranded: do not touch it again). */
int sxc_linux_gst_stop(SxcGstRun *run, guint timeout_ms) {
    if (!run || !run->pipeline) return -1;
    if (run->stopped) return 0;
    int rc = run_state_change(run, GST_STATE_NULL, timeout_ms, NULL);
    if (rc == -1) {
        record_diagnosis(run, "failed to stop GStreamer capture pipeline");
        return -1;
    }
    if (rc != 0) return rc;
    run->stopped = TRUE;
    detach_probes_and_signals(run);
    return 0;
}

int sxc_linux_gst_retired(SxcGstRun *run) {
    return run && run->stopped;
}

/* Copy the first recorded diagnosis into `out` under the lock: a callback
 * thread may be writing it. */
void sxc_linux_gst_diagnosis(SxcGstRun *run, char *out, guint out_size) {
    if (!out || !out_size) return;
    out[0] = '\0';
    if (!run) return;
    g_mutex_lock(&run->mutex);
    g_strlcpy(out, run->diagnosis, out_size);
    g_mutex_unlock(&run->mutex);
}

void sxc_linux_gst_free(SxcGstRun *run) {
    if (run && run->stopped) {
        release_run(run);
    }
}
