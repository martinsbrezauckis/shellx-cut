#pragma once

#define NOMINMAX
#include <windows.h>
#include <shellscalingapi.h>
#include <algorithm>
#include <cstdint>
#include <cwchar>

namespace sxc_picker {
// ds-allow: native-foreground-overlay The exact foreground Win32 picker cannot
// host React/CSS controls. Colors mirror tokens.css dark --surface-2, --ink,
// --cut-ink and --err; physical crop geometry is never CSS-scaled. OS-scaled
// Segoe UI text and the window's accessible name expose the instructions.
// Per-pixel alpha keeps the selected screen live and almost clear. Alpha 1
// retains this foreground window's mouse hit target so a second drag works.
class Visual {
public:
    Visual() = default;
    Visual(const Visual&) = delete;
    Visual& operator=(const Visual&) = delete;
    ~Visual() {
        if (dc_) { SelectObject(dc_, original_); DeleteDC(dc_); }
        if (bitmap_) DeleteObject(bitmap_);
        if (font_) DeleteObject(font_);
    }

    bool init(int width, int height) {
        if (width <= 0 || height <= 0 || static_cast<int64_t>(width) * height > 100000000) return false;
        BITMAPINFO info{};
        info.bmiHeader.biSize = sizeof(info.bmiHeader);
        info.bmiHeader.biWidth = width;
        info.bmiHeader.biHeight = -height;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        info.bmiHeader.biCompression = BI_RGB;
        dc_ = CreateCompatibleDC(nullptr);
        if (!dc_) return false;
        bitmap_ = CreateDIBSection(dc_, &info, DIB_RGB_COLORS, reinterpret_cast<void**>(&pixels_), nullptr, 0);
        if (!bitmap_ || !pixels_) return false;
        original_ = SelectObject(dc_, bitmap_);
        width_ = width;
        height_ = height;
        return true;
    }

    bool draw(HWND window, const RECT& desktop, const RECT& label_monitor,
              const RECT* crop, bool invalid) {
        if (!pixels_ || !dc_) return false;
        const uint32_t shade = 0x9a000000;
        std::fill_n(pixels_, static_cast<size_t>(width_) * height_, shade);
        if (crop) {
            const int left = clip(static_cast<int64_t>(crop->left) - desktop.left, width_);
            const int top = clip(static_cast<int64_t>(crop->top) - desktop.top, height_);
            const int right = clip(static_cast<int64_t>(crop->right) - desktop.left, width_);
            const int bottom = clip(static_cast<int64_t>(crop->bottom) - desktop.top, height_);
            // Mirrors the dark DS --err / --cut-ink selection colors. The
            // Win32 foreground overlay cannot load browser CSS variables.
            const uint32_t border = invalid ? 0xfff35858 : 0xff5b8def;
            for (int y = top; y < bottom; ++y) {
                auto* row = pixels_ + static_cast<size_t>(y) * width_;
                for (int x = left; x < right; ++x) {
                    row[x] = (x - left < 3 || right - x <= 3 || y - top < 3 || bottom - y <= 3)
                        ? border : 0x01000000;
                }
            }
        }
        const POINT label_origin{label_monitor.left, label_monitor.top};
        const HMONITOR monitor = MonitorFromPoint(label_origin, MONITOR_DEFAULTTONULL);
        DEVICE_SCALE_FACTOR scale{};
        if (!monitor || FAILED(GetScaleFactorForMonitor(monitor, &scale)) || scale <= 0) return false;
        const int text_height = MulDiv(14, static_cast<int>(scale), 100);
        if (!font_ || font_height_ != text_height) {
            if (font_) DeleteObject(font_);
            font_ = CreateFontW(-text_height, 0, 0, 0, FW_NORMAL, FALSE, FALSE, FALSE,
                DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS,
                ANTIALIASED_QUALITY, DEFAULT_PITCH | FF_DONTCARE, L"Segoe UI");
            font_height_ = text_height;
            if (!font_) return false;
        }
        const int padding = MulDiv(16, static_cast<int>(scale), 100);
        const int label_height = static_cast<int>(std::min(
            static_cast<int64_t>(label_monitor.bottom) - label_monitor.top,
            static_cast<int64_t>(MulDiv(66, static_cast<int>(scale), 100))));
        if (label_height <= 0) return false;
        const bool at_bottom = crop
            && static_cast<int64_t>(crop->top) - label_monitor.top < label_height;
        const int64_t raw_label_top = (at_bottom
            ? static_cast<int64_t>(label_monitor.bottom) - label_height
            : static_cast<int64_t>(label_monitor.top)) - desktop.top;
        const int label_top = clip(raw_label_top, height_);
        const int label_bottom = clip(raw_label_top + label_height, height_);
        const int label_left = clip(static_cast<int64_t>(label_monitor.left) - desktop.left, width_);
        const int label_right = clip(static_cast<int64_t>(label_monitor.right) - desktop.left, width_);
        if (label_top >= label_bottom || label_left >= label_right) return false;
        for (int y = label_top; y < label_bottom; ++y) {
            auto* row = pixels_ + static_cast<size_t>(y) * width_;
            std::fill(row + label_left, row + label_right, 0xff131312);
        }
        wchar_t label[160]{};
        if (crop && invalid) {
            std::swprintf(label, 160,
                L"Keep the area on this display and at least 32 x 32 pixels. %d x %d pixels",
                crop->right - crop->left, crop->bottom - crop->top);
        } else if (crop) {
            std::swprintf(label, 160, L"%d x %d pixels  |  Tab: display  Arrows: move  Shift+Arrows: size  Enter: use  Esc: cancel",
                crop->right - crop->left, crop->bottom - crop->top);
        } else if (invalid) {
            std::swprintf(label, 160, L"Area must be at least 32 x 32 pixels. Drag again or press Tab.");
        } else {
            std::swprintf(label, 160, L"Drag to choose an area, or press Tab for a keyboard selection. Esc cancels.");
        }
        // Standard Win32 accessibility exposes the window name even though
        // the live translucent surface is custom-painted. Keep it current.
        SetWindowTextW(window, label);
        SetBkMode(dc_, TRANSPARENT);
        SetTextColor(dc_, invalid ? RGB(243, 88, 88) : RGB(245, 245, 244));
        RECT label_rect{label_left + padding, label_top + padding / 2,
                        label_right - padding, label_bottom};
        const HGDIOBJ previous_font = SelectObject(dc_, font_);
        DrawTextW(dc_, label, -1, &label_rect, DT_LEFT | DT_WORDBREAK);
        SelectObject(dc_, previous_font);
        // GDI text on a 32-bit DIB does not reliably write the alpha byte.
        for (int y = label_top; y < label_bottom; ++y) {
            auto* row = pixels_ + static_cast<size_t>(y) * width_;
            for (int x = label_left; x < label_right; ++x) row[x] |= 0xff000000;
        }
        // A whole-display crop leaves no space outside for instructions. Keep
        // its exact border visible over the temporary instruction band.
        if (crop) {
            const int left = clip(static_cast<int64_t>(crop->left) - desktop.left, width_);
            const int top = clip(static_cast<int64_t>(crop->top) - desktop.top, height_);
            const int right = clip(static_cast<int64_t>(crop->right) - desktop.left, width_);
            const int bottom = clip(static_cast<int64_t>(crop->bottom) - desktop.top, height_);
            const uint32_t border = invalid ? 0xfff35858 : 0xff5b8def;
            for (int y = top; y < bottom; ++y) {
                auto* row = pixels_ + static_cast<size_t>(y) * width_;
                for (int x = left; x < right; ++x) {
                    if (x - left < 3 || right - x <= 3 || y - top < 3 || bottom - y <= 3)
                        row[x] = border;
                }
            }
        }
        POINT source{0, 0};
        POINT destination{desktop.left, desktop.top};
        SIZE size{width_, height_};
        BLENDFUNCTION blend{AC_SRC_OVER, 0, 255, AC_SRC_ALPHA};
        return UpdateLayeredWindow(window, nullptr, &destination, &size, dc_, &source, 0, &blend, ULW_ALPHA) != 0;
    }

private:
    static int clip(int64_t coordinate, int limit) {
        return static_cast<int>(std::min(std::max(coordinate, int64_t{0}), static_cast<int64_t>(limit)));
    }
    HDC dc_ = nullptr;
    HBITMAP bitmap_ = nullptr;
    HFONT font_ = nullptr;
    int font_height_ = 0;
    HGDIOBJ original_ = nullptr;
    uint32_t* pixels_ = nullptr;
    int width_ = 0;
    int height_ = 0;
};
} // namespace sxc_picker
