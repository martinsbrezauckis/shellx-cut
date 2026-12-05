/* Pre-encoder raw validation and pause gate. All run state is mutex protected.
   Raw observations stay raw for freshness/regression checks; each admitted
   sample carries its own compact shift for artifact projection at Stop. */
static gboolean camera_clock_map(guint64 value, guint64 from, guint64 to, guint64 *out) {
    if (value >= from) {
        if (value - from > G_MAXUINT64 - to) return FALSE;
        *out = to + (value - from);
    } else {
        if (from - value > to) return FALSE;
        *out = to - (from - value);
    }
    return GST_CLOCK_TIME_IS_VALID(*out);
}

/* A parsed H.264 access unit proves x264 and h264parse accepted the first
   provisional raw frame. The mux/file may still fail later; such a run cannot
   become durable media without normal finalization and verification. */
static GstPadProbeReturn observe_encoded(GstPad *pad, GstPadProbeInfo *info, gpointer user) {
    SxcCameraRun *run = user;
    GstBuffer *buffer = GST_PAD_PROBE_INFO_BUFFER(info);
    g_mutex_lock(&run->mutex);
    guint64 mono = run->pending_first_mono;
    guint64 expected = run->pending_first_running;
    gboolean bad = run->bad;
    g_mutex_unlock(&run->mutex);
    if (bad) return GST_PAD_PROBE_DROP;
    if (!mono || !buffer || !GST_CLOCK_TIME_IS_VALID(GST_BUFFER_PTS(buffer)))
        return GST_PAD_PROBE_OK;
    /* x264 shifts both the encoded PTS and the downstream TIME segment.
       Compare their common running-time coordinate, keeping exact frame identity. */
    GstEvent *event = gst_pad_get_sticky_event(pad, GST_EVENT_SEGMENT, 0);
    guint64 running = GST_CLOCK_TIME_NONE;
    if (event) {
        const GstSegment *segment = NULL;
        gst_event_parse_segment(event, &segment);
        if (segment && segment->format == GST_FORMAT_TIME)
            running = gst_segment_to_running_time(segment, GST_FORMAT_TIME, GST_BUFFER_PTS(buffer));
        gst_event_unref(event);
    }
    if (!GST_CLOCK_TIME_IS_VALID(running) || running != expected || !run->accepted ||
        run->accepted(run->gate_user, mono) != 0) {
        fail(run);
        return GST_PAD_PROBE_DROP;
    }
    g_mutex_lock(&run->mutex);
    run->pending_first_mono = 0;
    run->pending_first_running = 0;
    g_mutex_unlock(&run->mutex);
    return GST_PAD_PROBE_OK;
}

static GstPadProbeReturn observe(GstPad *pad, GstPadProbeInfo *info, gpointer user) {
    SxcCameraRun *run = user;
    if (GST_PAD_PROBE_INFO_TYPE(info) & GST_PAD_PROBE_TYPE_EVENT_DOWNSTREAM) {
        GstEvent *event = GST_PAD_PROBE_INFO_EVENT(info);
        if (GST_EVENT_TYPE(event) == GST_EVENT_SEGMENT) {
            const GstSegment *segment = NULL;
            gst_event_parse_segment(event, &segment);
            g_mutex_lock(&run->mutex);
            if (!segment || segment->format != GST_FORMAT_TIME || segment->rate != 1.0)
                run->bad = TRUE;
            else {
                gst_segment_copy_into(segment, &run->segment);
                run->has_segment = TRUE;
            }
            g_mutex_unlock(&run->mutex);
        }
        return GST_PAD_PROBE_OK;
    }
    if (!(GST_PAD_PROBE_INFO_TYPE(info) & GST_PAD_PROBE_TYPE_BUFFER))
        return GST_PAD_PROBE_OK;
    GstBuffer *buffer = GST_PAD_PROBE_INFO_BUFFER(info);
    g_mutex_lock(&run->mutex);
    if (run->bad || !run->opened || !run->has_segment || !buffer ||
        !GST_CLOCK_TIME_IS_VALID(GST_BUFFER_PTS(buffer)) ||
        !GST_CLOCK_TIME_IS_VALID(GST_BUFFER_DURATION(buffer)) ||
        GST_BUFFER_DURATION(buffer) == 0 || run->intervals->len >= 1000000) {
        run->bad = TRUE;
        g_mutex_unlock(&run->mutex);
        return GST_PAD_PROBE_DROP;
    }
    guint64 running = gst_segment_to_running_time(&run->segment, GST_FORMAT_TIME,
                                                   GST_BUFFER_PTS(buffer));
    guint64 base = gst_element_get_base_time(run->pipeline);
    if (!GST_CLOCK_TIME_IS_VALID(running) || !GST_CLOCK_TIME_IS_VALID(base) ||
        running > G_MAXUINT64 - base ||
        GST_BUFFER_DURATION(buffer) > G_MAXUINT64 - (running + base)) {
        run->bad = TRUE;
        g_mutex_unlock(&run->mutex);
        return GST_PAD_PROBE_DROP;
    }
    SxcInterval sample = { base + running, base + running + GST_BUFFER_DURATION(buffer) };
    /* Some V4L2 devices repeat their first PTS. Never encode the duplicate;
       later increasing native timestamps remain eligible. Regressions fail. */
    if (run->has_seen || run->intervals->len) {
        guint64 previous = run->has_seen ? run->last_seen :
            g_array_index(run->intervals, SxcInterval, run->intervals->len - 1).start;
        if (sample.start <= previous) {
            if (sample.start < previous) run->bad = TRUE;
            g_mutex_unlock(&run->mutex);
            return GST_PAD_PROBE_DROP;
        }
    }
    run->last_seen = sample.start;
    run->has_seen = TRUE;
    if (!run->width) {
        GstCaps *caps = gst_pad_get_current_caps(pad);
        const GstStructure *shape = caps ? gst_caps_get_structure(caps, 0) : NULL;
        gint w = 0, h = 0, n = 0, d = 0;
        if (!shape || !gst_structure_get_int(shape, "width", &w) ||
            !gst_structure_get_int(shape, "height", &h) ||
            !gst_structure_get_fraction(shape, "framerate", &n, &d) ||
            w <= 0 || h <= 0 || n <= 0 || d <= 0) run->bad = TRUE;
        else { run->width = w; run->height = h; run->fps_num = n; run->fps_den = d; }
        if (caps) gst_caps_unref(caps);
    }
    guint64 shift = 0;
    if (!run->bad && run->gate) {
        if (run->pending_first_mono) {
            g_mutex_unlock(&run->mutex);
            return GST_PAD_PROBE_DROP;
        }
        guint64 mono = 0;
        int admitted = camera_clock_map(sample.start, run->gst_anchor, run->mono_anchor, &mono)
            ? run->gate(run->gate_user, mono, &shift) : -1;
        if (admitted <= 0) {
            if (admitted < 0) run->bad = TRUE;
            g_mutex_unlock(&run->mutex);
            return GST_PAD_PROBE_DROP;
        }
        /* A camera may finish opening during a screen pause. Full capture
           compaction still maps its artifact, but encoder PTS needs only the
           pauses after its first admitted frame (mux normalizes that origin). */
        if (!run->intervals->len) run->encoder_shift_origin = shift;
        guint64 encoded_shift = shift >= run->encoder_shift_origin ? shift - run->encoder_shift_origin : 0;
        if (shift < run->encoder_shift_origin || sample.start < shift || GST_BUFFER_PTS(buffer) < encoded_shift ||
            (GST_CLOCK_TIME_IS_VALID(GST_BUFFER_DTS(buffer)) && GST_BUFFER_DTS(buffer) < encoded_shift))
            run->bad = TRUE;
        if (run->intervals->len) {
            guint last = run->intervals->len - 1;
            SxcInterval previous = g_array_index(run->intervals, SxcInterval, last);
            guint64 old_shift = g_array_index(run->shifts, guint64, last);
            if (sample.start < shift || sample.start - shift <= previous.start - old_shift)
                run->bad = TRUE;
        }
        if (!run->bad && encoded_shift) {
            buffer = gst_buffer_make_writable(buffer);
            GST_PAD_PROBE_INFO_DATA(info) = buffer;
            GST_BUFFER_PTS(buffer) -= encoded_shift;
            if (GST_CLOCK_TIME_IS_VALID(GST_BUFFER_DTS(buffer))) GST_BUFFER_DTS(buffer) -= encoded_shift;
        }
        if (!run->bad) {
            if (admitted == 2) {
                guint64 resume_running = gst_segment_to_running_time(
                    &run->segment, GST_FORMAT_TIME, GST_BUFFER_PTS(buffer));
                if (!GST_CLOCK_TIME_IS_VALID(resume_running)) {
                    run->bad = TRUE;
                    g_mutex_unlock(&run->mutex);
                    return GST_PAD_PROBE_DROP;
                }
                run->pending_first_mono = mono;
                run->pending_first_running = resume_running;
            }
            g_array_append_val(run->shifts, shift);
            /* A queued frame captured before the press cannot erase its
               freshness anchor, even if a callback admits that older sample. */
            if (run->has_pause && sample.start >= run->pause_start) run->has_pause = FALSE;
        }
    }
    if (!run->bad) g_array_append_val(run->intervals, sample);
    gboolean bad = run->bad;
    g_mutex_unlock(&run->mutex);
    return bad ? GST_PAD_PROBE_DROP : GST_PAD_PROBE_OK;
}
