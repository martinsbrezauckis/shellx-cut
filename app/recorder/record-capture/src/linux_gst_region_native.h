#ifndef SXC_LINUX_GST_REGION_NATIVE_H
#define SXC_LINUX_GST_REGION_NATIVE_H

#include <gst/gst.h>
#include <stdint.h>

typedef struct {
    uint32_t left;
    uint32_t top;
    uint32_t width;
    uint32_t height;
    uint32_t parent_width;
    uint32_t parent_height;
} SxcGstRegion;

/* The caller owns context through pipeline retirement. This callback must be
 * nonblocking and must never unwind; false permanently stops video retention. */
typedef int (*SxcGstRegionIsLive)(void *context);

/* Returns a floating bin with sink/src ghost pads. Caller adds it to its
 * pipeline; NULL returns an owned GError and no output is exposed. */
GstElement *sxc_linux_gst_region_new(
    const SxcGstRegion *region, SxcGstRegionIsLive is_live,
    void *context, GError **error);

#endif
