/* Standalone fixture. Cargo compiles this file only from Linux Rust tests. */
#include "linux_camera_native.c"
#include "linux_camera_native_test_support.h"

int main(int argc, char **argv) {
    if (argc != 2) return 2;
    if (strcmp(argv[1], "timestamp") == 0)
        return sxc_linux_camera_test_timestamp_contract();
    if (strcmp(argv[1], "encoded-resume") == 0)
        return sxc_linux_camera_test_encoded_resume_picture();
    if (strcmp(argv[1], "delayed-stop") == 0)
        return sxc_linux_camera_test_delayed_terminal_cut();
    if (strcmp(argv[1], "empty-source") == 0) {
        SxcCameraRun *run = sxc_linux_camera_test_empty();
        if (!run) return 3;
        int first = sxc_linux_camera_first(run, 200);
        int stop = sxc_linux_camera_stop(run, 200, 2000, G_MAXUINT64);
        int retired = sxc_linux_camera_retired(run);
        sxc_linux_camera_free(run);
        return first != 0 && stop != 0 && retired ? 0 : 4;
    }
    return 2;
}
