// Private foreground-owned Windows Region overlay.
// Foreground Tauri owns an exact DisplayConfig-bound rectangle; only the
// authenticated bridge may hand it to cutd.

#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <windowsx.h>
#include "windows_region_topology.h"
#include "windows_region_picker_geometry.h"
#include "windows_region_picker_visual.h"
#include <algorithm>
#include <cstdint>
#include <limits>
#include <vector>

extern "C" {
struct SXCWindowsNativePickerSelection {
    // The picker takes the physical target path and a SHA-256 fingerprint of
    // the active DisplayConfig topology in the same validated snapshot as the
    // crop. Neither raw value is a public or durable wire field.
    SXCWindowsTopologySnapshot topology;
    uint32_t left;
    uint32_t top;
    uint32_t width;
    uint32_t height;
    uint32_t parent_width;
    uint32_t parent_height;
};
enum SXCWindowsNativePickerResult : int32_t {
    SXCWindowsNativePickerPicked = 0,
    SXCWindowsNativePickerCancelled = 1,
    SXCWindowsNativePickerRefused = 2,
    SXCWindowsNativePickerFailure = 3,
};
int32_t sxc_windows_region_picker_present(
    HWND main_window,
    SXCWindowsNativePickerSelection* selection);
int32_t sxc_windows_region_picker_selection_is_current(
    const SXCWindowsNativePickerSelection* selection);
}
namespace {
constexpr wchar_t kPickerClass[] = L"ShellXCutPrivateWindowsRegionPicker";
constexpr int32_t kPickerPicked = SXCWindowsNativePickerPicked;
constexpr int32_t kPickerCancelled = SXCWindowsNativePickerCancelled;
constexpr int32_t kPickerRefused = SXCWindowsNativePickerRefused;
constexpr int32_t kPickerFailure = SXCWindowsNativePickerFailure;

struct PickerState {
    HWND hwnd = nullptr;
    HWND main_window = nullptr;
    RECT desktop{};
    RECT monitor{};
    SXCWindowsTopologySnapshot topology{};
    POINT anchor{};
    POINT current{};
    sxc_picker::Crop final{};
    sxc_picker::Visual visual;
    bool selecting = false;
    bool has_final = false;
    bool has_monitor = false;
    bool has_topology = false;
    bool invalid_selection = false;
    bool finished = false;
    int32_t result = kPickerFailure;
    SXCWindowsNativePickerSelection* output = nullptr;
};

bool dimensions(const RECT& rect, uint32_t* width, uint32_t* height) {
    const int64_t wide = static_cast<int64_t>(rect.right) - rect.left;
    const int64_t high = static_cast<int64_t>(rect.bottom) - rect.top;
    if (!width || !height || wide <= 0 || high <= 0
        || wide > std::numeric_limits<uint32_t>::max()
        || high > std::numeric_limits<uint32_t>::max()) {
        return false;
    }
    *width = static_cast<uint32_t>(wide);
    *height = static_cast<uint32_t>(high);
    return true;
}

POINT clamp_to_monitor(POINT point, const RECT& monitor) {
    // Mouse coordinates name pixel boundaries, including the final edge.
    point.x = std::min(std::max(point.x, monitor.left), monitor.right);
    point.y = std::min(std::max(point.y, monitor.top), monitor.bottom);
    return point;
}

bool choose_monitor(PickerState* state, POINT point) {
    if (!state) return false;
    const HMONITOR monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONULL);
    if (!monitor) return false;
    SXCWindowsTopologySnapshot topology{};
    if (!sxc_windows_topology_snapshot_for_monitor(monitor, &state->monitor, &topology)) return false;
    state->topology = topology;
    state->has_monitor = true;
    state->has_topology = true;
    return true;
}

POINT client_to_desktop(HWND hwnd, LPARAM lparam) {
    POINT point{GET_X_LPARAM(lparam), GET_Y_LPARAM(lparam)};
    ClientToScreen(hwnd, &point);
    return point;
}

void finish(PickerState* state, int32_t result) {
    if (!state || state->finished) return;
    state->finished = true;
    state->result = result;
    if (state->hwnd) DestroyWindow(state->hwnd);
}

bool final_crop(PickerState* state, sxc_picker::Crop* crop) {
    if (!state || !state->has_monitor || !state->has_topology || !crop) return false;
    if (state->selecting) {
        return sxc_picker::from_drag(state->monitor, state->anchor, state->current, crop);
    }
    if (!state->has_final) return false;
    *crop = state->final;
    return true;
}

void paint_overlay(PickerState* state) {
    if (!state || !state->hwnd) return;
    sxc_picker::Crop crop{};
    const bool valid = final_crop(state, &crop);
    RECT visible{};
    if (valid) {
        visible = {state->monitor.left + crop.left, state->monitor.top + crop.top,
                   state->monitor.left + crop.right, state->monitor.top + crop.bottom};
    }
    RECT label_monitor = state->monitor;
    if (!state->has_monitor) {
        MONITORINFO info{};
        info.cbSize = sizeof(info);
        POINT primary_point{0, 0};
        HMONITOR primary = MonitorFromPoint(primary_point, MONITOR_DEFAULTTOPRIMARY);
        if (!primary || !GetMonitorInfoW(primary, &info)) {
            finish(state, kPickerRefused);
            return;
        }
        label_monitor = info.rcMonitor;
    }
    if (!state->visual.draw(state->hwnd, state->desktop, label_monitor, valid ? &visible : nullptr,
                            state->invalid_selection)) {
        finish(state, kPickerFailure);
    }
}

bool topology_current(PickerState* state) {
    uint32_t width = 0;
    uint32_t height = 0;
    return state && state->has_topology
        && dimensions(state->monitor, &width, &height)
        && sxc_windows_topology_snapshot_is_current(&state->topology, width, height);
}

bool snap_even_crop(PickerState* state) {
    if (!state || !state->output) return false;
    sxc_picker::Crop crop{};
    if (!final_crop(state, &crop)) return false;
    uint32_t parent_width = 0;
    uint32_t parent_height = 0;
    if (!dimensions(state->monitor, &parent_width, &parent_height)
        || !sxc_windows_topology_snapshot_is_current(
            &state->topology, parent_width, parent_height)) {
        return false;
    }
    auto* output = state->output;
    *output = {};
    output->topology = state->topology;
    output->left = static_cast<uint32_t>(crop.left);
    output->top = static_cast<uint32_t>(crop.top);
    output->width = static_cast<uint32_t>(crop.right - crop.left);
    output->height = static_cast<uint32_t>(crop.bottom - crop.top);
    output->parent_width = parent_width;
    output->parent_height = parent_height;
    return true;
}

BOOL CALLBACK enumerate_monitor(HMONITOR monitor, HDC, LPRECT, LPARAM data) {
    reinterpret_cast<std::vector<HMONITOR>*>(data)->push_back(monitor);
    return TRUE;
}

bool keyboard_monitor(PickerState* state) {
    if (!state) return false;
    if (state->has_topology && !topology_current(state)) return false;
    std::vector<HMONITOR> monitors;
    if (!EnumDisplayMonitors(nullptr, nullptr, enumerate_monitor,
            reinterpret_cast<LPARAM>(&monitors)) || monitors.empty()) return false;
    HMONITOR current = nullptr;
    if (state->has_monitor) {
        POINT center{state->monitor.left + (state->monitor.right - state->monitor.left) / 2,
                     state->monitor.top + (state->monitor.bottom - state->monitor.top) / 2};
        current = MonitorFromPoint(center, MONITOR_DEFAULTTONULL);
    }
    auto it = std::find(monitors.begin(), monitors.end(), current);
    size_t index = it == monitors.end() ? 0 : (static_cast<size_t>(it - monitors.begin()) + 1) % monitors.size();
    SXCWindowsTopologySnapshot topology{};
    RECT monitor{};
    if (!sxc_windows_topology_snapshot_for_monitor(monitors[index], &monitor, &topology)
        || !sxc_picker::centered(monitor, &state->final)) return false;
    state->monitor = monitor;
    state->topology = topology;
    state->has_monitor = true;
    state->has_topology = true;
    state->has_final = true;
    state->invalid_selection = false;
    return true;
}

void edit_with_arrow(PickerState* state, WPARAM key) {
    if (!state || !state->has_final) return;
    if (!topology_current(state)) {
        finish(state, kPickerRefused);
        return;
    }
    int32_t dx = 0;
    int32_t dy = 0;
    if (key == VK_LEFT) dx = -2;
    if (key == VK_RIGHT) dx = 2;
    if (key == VK_UP) dy = -2;
    if (key == VK_DOWN) dy = 2;
    const bool resize = (GetKeyState(VK_SHIFT) & 0x8000) != 0;
    if (!sxc_picker::adjust(state->monitor, &state->final, dx, dy, resize)) {
        state->invalid_selection = true;
        MessageBeep(MB_ICONWARNING);
    } else {
        state->invalid_selection = false;
    }
    paint_overlay(state);
}

#include "windows_region_picker_events.h"

bool register_picker_class() {
    WNDCLASSEXW klass{};
    klass.cbSize = sizeof(klass);
    klass.hCursor = LoadCursorW(nullptr, MAKEINTRESOURCEW(32515));
    klass.hInstance = GetModuleHandleW(nullptr);
    klass.lpfnWndProc = picker_window_proc;
    klass.lpszClassName = kPickerClass;
    const ATOM registered = RegisterClassExW(&klass);
    return registered != 0 || GetLastError() == ERROR_CLASS_ALREADY_EXISTS;
}

bool exact_foreground_main_window_on_its_owner_thread(HWND main_window) {
    if (!main_window || !IsWindow(main_window) || GetForegroundWindow() != main_window) {
        return false;
    }
    DWORD process_id = 0;
    const DWORD owner_thread = GetWindowThreadProcessId(main_window, &process_id);
    return owner_thread != 0 && process_id == GetCurrentProcessId()
        && owner_thread == GetCurrentThreadId();
}

}  // namespace

extern "C" int32_t sxc_windows_region_picker_selection_is_current(
    const SXCWindowsNativePickerSelection* selection) {
    return selection && sxc_windows_topology_snapshot_is_current(
                            &selection->topology, selection->parent_width, selection->parent_height);
}

extern "C" int32_t sxc_windows_region_picker_present(
    HWND main_window,
    SXCWindowsNativePickerSelection* selection) {
    // The shell passes its exact Tauri `main` HWND from `run_on_main_thread`.
    // Process identity alone is insufficient: another window in the process
    // must not acquire a visual-capture admission, and a cross-thread call
    // must not create a second Win32 message loop for the Tauri window.
    if (!selection || !exact_foreground_main_window_on_its_owner_thread(main_window)) {
        return kPickerRefused;
    }
    *selection = {};

    // GetSystemMetrics and cursor/window coordinates are native physical pixels
    // only under a per-monitor-aware context. Restore the caller's context on
    // every exit; the Tauri shell itself remains responsible for its own DPI UI.
    const auto previous_dpi = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    if (!previous_dpi) return kPickerRefused;
    struct DpiContextRestore {
        DPI_AWARENESS_CONTEXT previous;
        ~DpiContextRestore() { SetThreadDpiAwarenessContext(previous); }
    } restore{previous_dpi};

    PickerState state{};
    state.main_window = main_window;
    state.output = selection;
    state.desktop.left = GetSystemMetrics(SM_XVIRTUALSCREEN);
    state.desktop.top = GetSystemMetrics(SM_YVIRTUALSCREEN);
    const int width = GetSystemMetrics(SM_CXVIRTUALSCREEN);
    const int height = GetSystemMetrics(SM_CYVIRTUALSCREEN);
    if (width <= 0 || height <= 0 || !register_picker_class()
        || !state.visual.init(width, height)) return kPickerRefused;

    HWND window = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
        kPickerClass,
        L"ShellX Cut private Region selection",
        WS_POPUP,
        state.desktop.left,
        state.desktop.top,
        width,
        height,
        main_window,
        nullptr,
        GetModuleHandleW(nullptr),
        &state);
    if (!window) return kPickerFailure;
    if (GetWindow(window, GW_OWNER) != main_window
        || GetWindowThreadProcessId(window, nullptr) != GetCurrentThreadId()) {
        DestroyWindow(window);
        return kPickerRefused;
    }
    paint_overlay(&state);
    if (state.finished) return state.result;
    ShowWindow(window, SW_SHOWNORMAL);
    SetWindowPos(window, HWND_TOPMOST, state.desktop.left, state.desktop.top, width, height, SWP_SHOWWINDOW);
    SetForegroundWindow(window);
    SetFocus(window);
    if (GetForegroundWindow() != window) {
        finish(&state, kPickerRefused);
        return kPickerRefused;
    }
    SetTimer(window, 1, 500, nullptr);

    MSG message{};
    while (!state.finished) {
        const BOOL received = GetMessageW(&message, nullptr, 0, 0);
        if (received == 0) {
            // This nested picker runs on Tauri's main event-loop thread. A
            // WM_QUIT belongs to that outer loop, so return it after ending
            // the modal picker rather than accidentally consuming shutdown.
            PostQuitMessage(static_cast<int>(message.wParam));
            finish(&state, kPickerFailure);
            break;
        }
        if (received == -1) {
            finish(&state, kPickerFailure);
            break;
        }
        TranslateMessage(&message);
        DispatchMessageW(&message);
    }
    return state.result;
}
