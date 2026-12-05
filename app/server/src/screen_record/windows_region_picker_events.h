// Win32 input/state transitions for the private foreground picker.
// Included inside the picker implementation's anonymous namespace.
#pragma once

LRESULT CALLBACK picker_window_proc(HWND hwnd, UINT message, WPARAM wparam, LPARAM lparam) {
    auto* state = reinterpret_cast<PickerState*>(GetWindowLongPtrW(hwnd, GWLP_USERDATA));
    if (message == WM_NCCREATE) {
        state = reinterpret_cast<PickerState*>(reinterpret_cast<CREATESTRUCTW*>(lparam)->lpCreateParams);
        if (!state) return FALSE;
        state->hwnd = hwnd;
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, reinterpret_cast<LONG_PTR>(state));
    }
    switch (message) {
        case WM_ACTIVATE:
            if (state && (LOWORD(wparam) == WA_INACTIVE
                || GetWindow(hwnd, GW_OWNER) != state->main_window)) {
                finish(state, kPickerRefused);
            }
            return 0;
        case WM_ACTIVATEAPP:
            if (state && !wparam) finish(state, kPickerRefused);
            return 0;
        case WM_DISPLAYCHANGE:
        case WM_DPICHANGED:
            if (state) finish(state, kPickerRefused);
            return 0;
        case WM_TIMER:
            if (state && (state->has_topology && !topology_current(state)))
                finish(state, kPickerRefused);
            return 0;
        case WM_CANCELMODE:
            if (state) finish(state, kPickerCancelled);
            return 0;
        case WM_CLOSE:
            if (state) finish(state, kPickerCancelled);
            return 0;
        case WM_SETCURSOR:
            SetCursor(LoadCursorW(nullptr, MAKEINTRESOURCEW(32515)));
            return TRUE;
        case WM_LBUTTONDOWN: {
            if (!state) return 0;
            if (state->has_topology && !topology_current(state)) {
                finish(state, kPickerRefused);
                return 0;
            }
            POINT point = client_to_desktop(hwnd, lparam);
            if (!choose_monitor(state, point)) {
                finish(state, kPickerRefused);
                return 0;
            }
            state->anchor = clamp_to_monitor(point, state->monitor);
            state->current = state->anchor;
            state->selecting = true;
            state->invalid_selection = false;
            state->has_final = false;
            SetCapture(hwnd);
            paint_overlay(state);
            return 0;
        }
        case WM_MOUSEMOVE:
            if (state && state->selecting && state->has_monitor) {
                state->current = clamp_to_monitor(client_to_desktop(hwnd, lparam), state->monitor);
                state->invalid_selection = false;
                paint_overlay(state);
            }
            return 0;
        case WM_LBUTTONUP:
            if (state && state->selecting) {
                state->current = clamp_to_monitor(client_to_desktop(hwnd, lparam), state->monitor);
                state->selecting = false;
                state->has_final = sxc_picker::from_drag(
                    state->monitor, state->anchor, state->current, &state->final);
                state->invalid_selection = !state->has_final;
                if (GetCapture() == hwnd) ReleaseCapture();
                paint_overlay(state);
            }
            return 0;
        case WM_CAPTURECHANGED:
            if (state && state->selecting && reinterpret_cast<HWND>(lparam) != hwnd)
                finish(state, kPickerRefused);
            return 0;
        case WM_KEYDOWN:
            if (!state) return 0;
            if (wparam == VK_TAB) {
                if (state->selecting) {
                    state->selecting = false;
                    if (GetCapture() == hwnd) ReleaseCapture();
                }
                if (!keyboard_monitor(state)) finish(state, kPickerRefused);
                else paint_overlay(state);
                return 0;
            }
            if (wparam == VK_LEFT || wparam == VK_RIGHT || wparam == VK_UP || wparam == VK_DOWN) {
                edit_with_arrow(state, wparam);
                return 0;
            }
            if (wparam == VK_ESCAPE) {
                finish(state, kPickerCancelled);
                return 0;
            }
            if (wparam == VK_RETURN) {
                if (GetForegroundWindow() != hwnd) {
                    finish(state, kPickerRefused);
                } else if (state->has_topology && !topology_current(state)) {
                    finish(state, kPickerRefused);
                } else if (snap_even_crop(state)) {
                    state->selecting = false;
                    if (GetCapture() == hwnd) ReleaseCapture();
                    finish(state, kPickerPicked);
                } else {
                    state->invalid_selection = true;
                    MessageBeep(MB_ICONWARNING);
                    paint_overlay(state);
                }
                return 0;
            }
            break;
        case WM_PAINT:
            if (state) {
                PAINTSTRUCT paint{};
                BeginPaint(hwnd, &paint);
                EndPaint(hwnd, &paint);
                paint_overlay(state);
                return 0;
            }
            break;
    }
    return DefWindowProcW(hwnd, message, wparam, lparam);
}
