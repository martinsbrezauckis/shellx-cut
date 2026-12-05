/* Exact pre-encode crop for a portal Monitor stream. The input pad checks
 * producer CAPS before videocrop and before either encoder/preview tee branch. */
#include "linux_gst_region_native.h"

#include <limits.h>

typedef struct {
    GstElement *bin; /* Owned by the pad's parent for the probe lifetime. */
    guint32 parent_width;
    guint32 parent_height;
    GMutex mutex;
    gboolean accepted;
    gboolean failed;
    gboolean error_posted;
    GstCaps *first_caps;
    gchar *first_stream_id;
    SxcGstRegionIsLive is_live;
    void *live_context;
    gboolean ended;
} SxcRegionGuard;

static GQuark sxc_region_error_quark(void) {
    return g_quark_from_static_string("sxc-linux-region-error");
}

static void sxc_region_guard_free(gpointer data) {
    SxcRegionGuard *guard = data;
    if (guard->first_caps) gst_caps_unref(guard->first_caps);
    g_free(guard->first_stream_id);
    g_mutex_clear(&guard->mutex);
    g_free(guard);
}

static gboolean sxc_region_valid(const SxcGstRegion *r) {
    if (!r || r->parent_width == 0 || r->parent_height == 0 ||
        r->parent_width > G_MAXINT || r->parent_height > G_MAXINT ||
        r->left > G_MAXINT || r->top > G_MAXINT ||
        r->width > G_MAXINT || r->height > G_MAXINT ||
        r->width < 32 || r->height < 32 ||
        ((r->left | r->top | r->width | r->height) & 1u) != 0) {
        return FALSE;
    }
    /* Subtraction avoids overflow in an untrusted rectangle. */
    return r->left <= r->parent_width &&
           r->top <= r->parent_height &&
           r->width <= r->parent_width - r->left &&
           r->height <= r->parent_height - r->top;
}

static void sxc_region_post_error(SxcRegionGuard *guard, const char *reason) {
    GError *error = g_error_new_literal(
        sxc_region_error_quark(), 1, reason);
    GstMessage *message = gst_message_new_error(
        GST_OBJECT(guard->bin), error,
        "The selected portal Monitor changed or stopped before the region could be retained.");
    gst_element_post_message(guard->bin, message);
    g_error_free(error);
}

static GstPadProbeReturn sxc_region_guard_probe(
    GstPad *pad, GstPadProbeInfo *info, gpointer user_data) {
    (void)pad;
    SxcRegionGuard *guard = user_data;
    const GstPadProbeType type = GST_PAD_PROBE_INFO_TYPE(info);
    gboolean post = FALSE;
    const char *reason = NULL;
    gboolean allow = FALSE;
    gboolean finalization_event = FALSE;

    g_mutex_lock(&guard->mutex);
    if (type & (GST_PAD_PROBE_TYPE_EVENT_DOWNSTREAM | GST_PAD_PROBE_TYPE_EVENT_FLUSH)) {
        GstEvent *event = GST_PAD_PROBE_INFO_EVENT(info);
        if (event && (GST_EVENT_TYPE(event) == GST_EVENT_EOS ||
                      GST_EVENT_TYPE(event) == GST_EVENT_FLUSH_START ||
                      GST_EVENT_TYPE(event) == GST_EVENT_FLUSH_STOP)) {
            finalization_event = TRUE;
            if (GST_EVENT_TYPE(event) == GST_EVENT_EOS) guard->ended = TRUE;
        }
        if (event && GST_EVENT_TYPE(event) == GST_EVENT_STREAM_START) {
            const gchar *stream_id = NULL;
            gst_event_parse_stream_start(event, &stream_id);
            if (!stream_id || (guard->first_stream_id &&
                    !g_str_equal(guard->first_stream_id, stream_id))) {
                guard->failed = TRUE;
                reason = "The shared display source changed. Recording stopped; keep the saved part and choose the area again.";
            } else if (!guard->first_stream_id) {
                guard->first_stream_id = g_strdup(stream_id);
            }
        }
        if (event && GST_EVENT_TYPE(event) == GST_EVENT_CAPS) {
            GstCaps *caps = NULL;
            gst_event_parse_caps(event, &caps);
            const GstStructure *structure = caps && gst_caps_is_fixed(caps) &&
                gst_caps_get_size(caps) == 1 ? gst_caps_get_structure(caps, 0) : NULL;
            gint width = 0;
            gint height = 0;
            const gboolean valid = structure &&
                g_str_equal(gst_structure_get_name(structure), "video/x-raw") &&
                gst_structure_get_int(structure, "width", &width) &&
                gst_structure_get_int(structure, "height", &height) &&
                width == (gint)guard->parent_width &&
                height == (gint)guard->parent_height &&
                (!guard->first_caps || gst_caps_is_equal(guard->first_caps, caps));
            if (!valid) {
                guard->failed = TRUE;
                reason = "The shared display's pixel size changed. Recording stopped; keep the saved part and choose the area again.";
            } else if (!guard->failed) {
                if (!guard->first_caps) guard->first_caps = gst_caps_ref(caps);
                guard->accepted = TRUE;
            }
        }
    }
    const gboolean pixel_payload =
        (type & (GST_PAD_PROBE_TYPE_BUFFER | GST_PAD_PROBE_TYPE_BUFFER_LIST)) != 0;
    if (pixel_payload && !guard->failed &&
        (guard->ended || !guard->is_live(guard->live_context))) {
        guard->failed = TRUE;
        reason = "The shared display closed or changed. Recording stopped; keep the saved part and choose the area again.";
    }
    if (guard->failed && !guard->error_posted) {
        guard->error_posted = TRUE;
        post = TRUE;
    }
    allow = finalization_event ||
            (!guard->failed && (!pixel_payload || guard->accepted));
    g_mutex_unlock(&guard->mutex);
    if (post) sxc_region_post_error(guard, reason);
    return allow ? GST_PAD_PROBE_OK : GST_PAD_PROBE_DROP;
}

GstElement *sxc_linux_gst_region_new(
    const SxcGstRegion *region, SxcGstRegionIsLive is_live,
    void *context, GError **error) {
    if (!is_live) {
        g_set_error_literal(error, sxc_region_error_quark(), 1,
            "The selected display has no live portal guard. Choose the area again.");
        return NULL;
    }
    if (!sxc_region_valid(region)) {
        g_set_error_literal(error, sxc_region_error_quark(), 1,
            "Choose an even area of at least 32 × 32 pixels inside this display.");
        return NULL;
    }
    GstElement *bin = gst_bin_new("exact-region-crop");
    GstElement *crop = gst_element_factory_make("videocrop", "region-crop");
    GstElement *output_caps = gst_element_factory_make("capsfilter", "region-output-size");
    if (!bin || !crop || !output_caps) {
        g_set_error_literal(error, sxc_region_error_quark(), 2,
            "The GStreamer videocrop or capsfilter element is unavailable. Install the GStreamer Good plugins, then try again.");
        if (bin) gst_object_unref(bin);
        if (crop) gst_object_unref(crop);
        if (output_caps) gst_object_unref(output_caps);
        return NULL;
    }
    const guint32 right = region->parent_width - region->left - region->width;
    const guint32 bottom = region->parent_height - region->top - region->height;
    g_object_set(crop, "left", (gint)region->left,
                "top", (gint)region->top,
                "right", (gint)right,
                "bottom", (gint)bottom, NULL);
    GstCaps *caps = gst_caps_new_simple("video/x-raw",
        "width", G_TYPE_INT, (gint)region->width,
        "height", G_TYPE_INT, (gint)region->height, NULL);
    g_object_set(output_caps, "caps", caps, NULL);
    gst_caps_unref(caps);
    gst_bin_add_many(GST_BIN(bin), crop, output_caps, NULL);
    if (!gst_element_link(crop, output_caps)) {
        g_set_error_literal(error, sxc_region_error_quark(), 3,
            "The selected area could not be linked to the recorder.");
        gst_object_unref(bin);
        return NULL;
    }
    GstPad *crop_sink = gst_element_get_static_pad(crop, "sink");
    GstPad *caps_src = gst_element_get_static_pad(output_caps, "src");
    if (!crop_sink || !caps_src) {
        g_set_error_literal(error, sxc_region_error_quark(), 3,
            "The selected area's video pads are unavailable.");
        if (crop_sink) gst_object_unref(crop_sink);
        if (caps_src) gst_object_unref(caps_src);
        gst_object_unref(bin);
        return NULL;
    }
    GstPad *sink = gst_ghost_pad_new("sink", crop_sink);
    GstPad *src = gst_ghost_pad_new("src", caps_src);
    gst_object_unref(crop_sink);
    gst_object_unref(caps_src);
    if (!sink || !src || !gst_element_add_pad(bin, sink) ||
        !gst_element_add_pad(bin, src)) {
        g_set_error_literal(error, sxc_region_error_quark(), 3,
            "The selected area could not expose video pads.");
        if (sink && !GST_OBJECT_PARENT(sink)) gst_object_unref(sink);
        if (src && !GST_OBJECT_PARENT(src)) gst_object_unref(src);
        gst_object_unref(bin);
        return NULL;
    }
    SxcRegionGuard *guard = g_new0(SxcRegionGuard, 1);
    guard->bin = bin;
    guard->parent_width = region->parent_width;
    guard->parent_height = region->parent_height;
    guard->is_live = is_live;
    guard->live_context = context;
    g_mutex_init(&guard->mutex);
    if (!gst_pad_add_probe(sink,
            GST_PAD_PROBE_TYPE_BUFFER | GST_PAD_PROBE_TYPE_BUFFER_LIST |
            GST_PAD_PROBE_TYPE_EVENT_DOWNSTREAM | GST_PAD_PROBE_TYPE_EVENT_FLUSH,
            sxc_region_guard_probe, guard, sxc_region_guard_free)) {
        g_set_error_literal(error, sxc_region_error_quark(), 3,
            "The selected area could not validate the live display.");
        sxc_region_guard_free(guard);
        gst_object_unref(bin);
        return NULL;
    }
    return bin;
}
