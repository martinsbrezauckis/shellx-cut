#pragma once

#define NOMINMAX
#include <windows.h>
#include <algorithm>
#include <cstdint>

namespace sxc_picker {
constexpr int32_t minimum_size = 32;

struct Crop {
    int32_t left;
    int32_t top;
    int32_t right;
    int32_t bottom;
};

inline bool from_drag(const RECT& monitor, POINT first, POINT second, Crop* crop) {
    if (!crop) return false;
    const int64_t width = static_cast<int64_t>(monitor.right) - monitor.left;
    const int64_t height = static_cast<int64_t>(monitor.bottom) - monitor.top;
    if (width < minimum_size || height < minimum_size) return false;
    int64_t left = std::min(first.x, second.x) - static_cast<int64_t>(monitor.left);
    int64_t top = std::min(first.y, second.y) - static_cast<int64_t>(monitor.top);
    int64_t right = std::max(first.x, second.x) - static_cast<int64_t>(monitor.left);
    int64_t bottom = std::max(first.y, second.y) - static_cast<int64_t>(monitor.top);
    if (left < 0 || top < 0 || right > width || bottom > height) return false;
    left &= ~int64_t{1};
    top &= ~int64_t{1};
    right = (right + 1) & ~int64_t{1};
    bottom = (bottom + 1) & ~int64_t{1};
    if (right > width) right = width & ~int64_t{1};
    if (bottom > height) bottom = height & ~int64_t{1};
    if (right - left < minimum_size
        || bottom - top < minimum_size) return false;
    *crop = {static_cast<int32_t>(left), static_cast<int32_t>(top),
             static_cast<int32_t>(right), static_cast<int32_t>(bottom)};
    return true;
}

inline bool centered(const RECT& monitor, Crop* crop) {
    const int64_t width = static_cast<int64_t>(monitor.right) - monitor.left;
    const int64_t height = static_cast<int64_t>(monitor.bottom) - monitor.top;
    if (!crop || width < minimum_size || height < minimum_size) return false;
    const int32_t left = static_cast<int32_t>(((width - minimum_size) / 2) & ~int64_t{1});
    const int32_t top = static_cast<int32_t>(((height - minimum_size) / 2) & ~int64_t{1});
    *crop = {left, top, left + minimum_size, top + minimum_size};
    return true;
}

inline bool adjust(const RECT& monitor, Crop* crop, int32_t dx, int32_t dy, bool resize) {
    if (!crop || ((dx | dy) & 1)) return false;
    const int64_t width = static_cast<int64_t>(monitor.right) - monitor.left;
    const int64_t height = static_cast<int64_t>(monitor.bottom) - monitor.top;
    const int64_t left = static_cast<int64_t>(crop->left) + (resize ? 0 : dx);
    const int64_t top = static_cast<int64_t>(crop->top) + (resize ? 0 : dy);
    const int64_t right = static_cast<int64_t>(crop->right) + dx;
    const int64_t bottom = static_cast<int64_t>(crop->bottom) + dy;
    if (left < 0 || top < 0 || right > width || bottom > height
        || right - left < minimum_size || bottom - top < minimum_size) return false;
    *crop = {static_cast<int32_t>(left), static_cast<int32_t>(top),
             static_cast<int32_t>(right), static_cast<int32_t>(bottom)};
    return true;
}
} // namespace sxc_picker
