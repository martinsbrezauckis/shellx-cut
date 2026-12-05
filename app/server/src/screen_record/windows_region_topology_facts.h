#pragma once

#include <windows.h>
#include <shellscalingapi.h>
#include <cstdint>
#include <string>
#include <vector>

namespace sxc_topology {
inline void append_fact(std::vector<UCHAR>* bytes, uint32_t value) {
    for (unsigned shift = 0; shift < 32; shift += 8)
        bytes->push_back(static_cast<UCHAR>(value >> shift));
}

// Capture the active source mode and the effective scale Windows reports for
// its exact GDI monitor. These private bytes enter only the topology hash.
inline bool append_source_facts(
    const DISPLAYCONFIG_PATH_INFO& path,
    const std::vector<DISPLAYCONFIG_MODE_INFO>& modes,
    const std::wstring& expected_gdi,
    std::vector<UCHAR>* output) {
    if (!output) return false;
    const DISPLAYCONFIG_MODE_INFO* source_mode = nullptr;
    for (const auto& mode : modes) {
        if (mode.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE
            && mode.adapterId.HighPart == path.sourceInfo.adapterId.HighPart
            && mode.adapterId.LowPart == path.sourceInfo.adapterId.LowPart
            && mode.id == path.sourceInfo.id) {
            if (source_mode) return false;
            source_mode = &mode;
        }
    }
    if (!source_mode) return false;
    const auto& sourceMode = source_mode->sourceMode;
    POINT point{sourceMode.position.x, sourceMode.position.y};
    const HMONITOR monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONULL);
    MONITORINFOEXW info{};
    info.cbSize = sizeof(info);
    if (!monitor || !GetMonitorInfoW(monitor, &info)
        || expected_gdi != info.szDevice) return false;
    DEVICE_SCALE_FACTOR scale{};
    if (FAILED(GetScaleFactorForMonitor(monitor, &scale)) || scale <= 0) return false;
    const int64_t width = static_cast<int64_t>(info.rcMonitor.right) - info.rcMonitor.left;
    const int64_t height = static_cast<int64_t>(info.rcMonitor.bottom) - info.rcMonitor.top;
    if (width <= 0 || height <= 0 || width > UINT32_MAX || height > UINT32_MAX) return false;

    append_fact(output, static_cast<uint32_t>(path.sourceInfo.adapterId.LowPart));
    append_fact(output, static_cast<uint32_t>(path.sourceInfo.adapterId.HighPart));
    append_fact(output, path.sourceInfo.id);
    append_fact(output, static_cast<uint32_t>(path.targetInfo.adapterId.LowPart));
    append_fact(output, static_cast<uint32_t>(path.targetInfo.adapterId.HighPart));
    append_fact(output, path.targetInfo.id);
    append_fact(output, sourceMode.width);
    append_fact(output, sourceMode.height);
    append_fact(output, static_cast<uint32_t>(sourceMode.pixelFormat));
    append_fact(output, static_cast<uint32_t>(sourceMode.position.x));
    append_fact(output, static_cast<uint32_t>(sourceMode.position.y));
    append_fact(output, static_cast<uint32_t>(info.rcMonitor.left));
    append_fact(output, static_cast<uint32_t>(info.rcMonitor.top));
    append_fact(output, static_cast<uint32_t>(width));
    append_fact(output, static_cast<uint32_t>(height));
    append_fact(output, static_cast<uint32_t>(scale));
    append_fact(output, static_cast<uint32_t>(path.targetInfo.rotation));
    append_fact(output, static_cast<uint32_t>(path.targetInfo.scaling));
    append_fact(output, path.targetInfo.refreshRate.Numerator);
    append_fact(output, path.targetInfo.refreshRate.Denominator);
    append_fact(output, static_cast<uint32_t>(path.targetInfo.scanLineOrdering));
    append_fact(output, static_cast<uint32_t>(path.targetInfo.outputTechnology));
    append_fact(output, path.flags);
    return true;
}
} // namespace sxc_topology
