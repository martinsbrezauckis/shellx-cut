/* Read-only native camera run evidence after the writer is retired. */
guint sxc_linux_camera_count(SxcCameraRun *run) {
    return run && run->stopped ? run->intervals->len : 0;
}

int sxc_linux_camera_interval(SxcCameraRun *run, guint index, guint64 *start, guint64 *end) {
    if (!run || !run->stopped || index >= run->intervals->len) return -1;
    SxcInterval value = g_array_index(run->intervals, SxcInterval, index);
    guint64 shift = run->shifts ? g_array_index(run->shifts, guint64, index) : 0;
    *start = value.start - shift;
    *end = value.end - shift;
    return 0;
}

int sxc_linux_camera_shape(SxcCameraRun *run, guint *w, guint *h, guint *n, guint *d) {
    if (!run || !run->stopped || !run->width || !run->height || !run->fps_num || !run->fps_den) return -1;
    *w = run->width; *h = run->height; *n = run->fps_num; *d = run->fps_den;
    return 0;
}

int sxc_linux_camera_clock_pair(SxcCameraRun *run, guint64 *gst, guint64 *mono) {
    if (!run || !run->clock) return -1;
    struct timespec before, after;
    if (clock_gettime(CLOCK_MONOTONIC, &before) != 0) return -1;
    *gst = gst_clock_get_time(run->clock);
    if (clock_gettime(CLOCK_MONOTONIC, &after) != 0) return -1;
    guint64 lo = (guint64)before.tv_sec * 1000000000ULL + (guint64)before.tv_nsec;
    guint64 hi = (guint64)after.tv_sec * 1000000000ULL + (guint64)after.tv_nsec;
    if (hi < lo || hi - lo > 1000000ULL) return -1;
    *mono = lo + (hi - lo) / 2;
    return 0;
}
