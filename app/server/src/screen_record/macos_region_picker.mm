// macos_region_picker.mm — private visual macOS display-region picker.
//
// This is deliberately an AppKit-only, synchronous modal overlay. It accepts
// no coordinates and returns no image, title, display handle, or screen-space
// geometry to Rust: after explicit Enter confirmation it emits only a
// display-local, even native-pixel crop plus the transient display number. It
// is compiled into the foreground Tauri shell (not cutd); the authenticated
// child-only handoff immediately replaces that number with cutd's opaque exact
// monitor identity and burns a server-private one-use ticket. Escape is a
// cancellation; an invalid/changed visual selection refuses in place.

#import <AppKit/AppKit.h>
#import <CoreGraphics/CoreGraphics.h>
#include <algorithm>
#include <cmath>
#include <cstdint>
#include <limits>

extern "C" {

struct SXCNativePickerSelection {
    uint32_t display_id;
    uint32_t left;
    uint32_t top;
    uint32_t width;
    uint32_t height;
    uint32_t parent_width;
    uint32_t parent_height;
};

// Keep these values in lockstep with the foreground Tauri Rust bridge. They
// are a tiny private C ABI, not a wire protocol or a public command result.
enum SXCNativePickerResult : int32_t {
    SXCNativePickerPicked = 0,
    SXCNativePickerCancelled = 1,
    SXCNativePickerRefused = 2,
    SXCNativePickerFailure = 3,
};

}

namespace {

constexpr uint32_t kKeyboardPhysicalStep = 2;
constexpr uint32_t kMinimumPhysicalExtent = 32;
constexpr double kIntegralTolerance = 0.01;

bool finite_number(double value) {
    return std::isfinite(value);
}

bool integral_u32(double value, uint32_t* output) {
    if (!output || !finite_number(value) || value < 0.0
        || value > static_cast<double>(std::numeric_limits<uint32_t>::max())) {
        return false;
    }
    const double rounded = std::round(value);
    if (std::fabs(value - rounded) > kIntegralTolerance) return false;
    *output = static_cast<uint32_t>(rounded);
    return true;
}

bool even_range(double start, double end, uint32_t limit, uint32_t* out_start, uint32_t* out_extent) {
    if (!out_start || !out_extent || !finite_number(start) || !finite_number(end)
        || start < 0.0 || end <= start || end > static_cast<double>(limit)) {
        return false;
    }
    const double floored_start = std::floor(start);
    const double ceiled_end = std::ceil(end);
    if (floored_start < 0.0 || ceiled_end > static_cast<double>(limit)
        || floored_start > static_cast<double>(std::numeric_limits<uint32_t>::max())
        || ceiled_end > static_cast<double>(std::numeric_limits<uint32_t>::max())) {
        return false;
    }
    uint64_t aligned_start = static_cast<uint64_t>(floored_start) & ~uint64_t{1};
    uint64_t aligned_end = static_cast<uint64_t>(ceiled_end);
    if (aligned_end & 1U) ++aligned_end;
    if (aligned_end <= aligned_start || aligned_end > limit || aligned_end - aligned_start < kMinimumPhysicalExtent
        || aligned_end - aligned_start > std::numeric_limits<uint32_t>::max()) {
        return false;
    }
    *out_start = static_cast<uint32_t>(aligned_start);
    *out_extent = static_cast<uint32_t>(aligned_end - aligned_start);
    return true;
}

bool screen_geometry(NSScreen* screen, uint32_t* display_id, uint32_t* width, uint32_t* height) {
    if (!screen || !display_id || !width || !height) return false;
    NSNumber* number = [screen.deviceDescription objectForKey:@"NSScreenNumber"];
    const unsigned long long native_id = number.unsignedLongLongValue;
    NSRect backing = [screen convertRectToBacking:screen.frame];
    if (!number || native_id == 0 || native_id > UINT32_MAX
        || !integral_u32(std::fabs(backing.size.width), width)
        || !integral_u32(std::fabs(backing.size.height), height)
        || *width < kMinimumPhysicalExtent || *height < kMinimumPhysicalExtent) return false;
    *display_id = static_cast<uint32_t>(native_id);
    return true;
}

uint32_t display_mode_id(uint32_t display_id) {
    CGDisplayModeRef mode = CGDisplayCopyDisplayMode(display_id);
    if (!mode) return 0;
    uint32_t mode_id = CGDisplayModeGetIODisplayModeID(mode);
    CGDisplayModeRelease(mode);
    return mode_id;
}

NSScreen* screen_for_point(NSPoint point) {
    for (NSScreen* screen in [NSScreen screens]) {
        // AppKit is bottom-left; include its upper edge so Quartz's physical
        // top-left pixel (0,0) belongs to this display, not its neighbour.
        NSRect frame = screen.frame;
        if (point.x >= NSMinX(frame) && point.x < NSMaxX(frame)
            && point.y > NSMinY(frame) && point.y <= NSMaxY(frame)) return screen;
    }
    return nil;
}

NSRect union_of_screens() {
    NSRect desktop = NSZeroRect;
    bool has_screen = false;
    for (NSScreen* screen in [NSScreen screens]) {
        desktop = has_screen ? NSUnionRect(desktop, screen.frame) : screen.frame;
        has_screen = true;
    }
    return desktop;
}

NSRect normalized_clamped_rect(NSPoint first, NSPoint second, NSRect bounds) {
    first.x = std::min(std::max(first.x, NSMinX(bounds)), NSMaxX(bounds));
    first.y = std::min(std::max(first.y, NSMinY(bounds)), NSMaxY(bounds));
    second.x = std::min(std::max(second.x, NSMinX(bounds)), NSMaxX(bounds));
    second.y = std::min(std::max(second.y, NSMinY(bounds)), NSMaxY(bounds));
    return NSMakeRect(
        std::min(first.x, second.x),
        std::min(first.y, second.y),
        std::fabs(second.x - first.x),
        std::fabs(second.y - first.y));
}

}  // namespace

@interface SXCRegionPickerPanel : NSPanel
@end

@implementation SXCRegionPickerPanel

- (BOOL)canBecomeKeyWindow { return YES; }
- (BOOL)canBecomeMainWindow { return YES; }

- (void)resignKeyWindow {
    [super resignKeyWindow];
    // A crop preview is trustworthy only while this owned modal panel retains
    // focus. Do not leave a confirmed-looking selection alive after another
    // app, Space, or panel takes focus; the Rust ticket owner receives a typed
    // refusal and cannot reserve capture from this interaction.
    if ([NSApp modalWindow] == self) {
        [NSApp stopModalWithCode:SXCNativePickerRefused];
    }
}

@end

#import "macos_region_picker_view.h"

extern "C" int32_t sxc_macos_region_picker_is_main_thread() {
    return [NSThread isMainThread] ? 1 : 0;
}

extern "C" int32_t sxc_macos_region_picker_present(SXCNativePickerSelection* selection) {
    // AppKit is main-thread-only. cutd is intentionally never an AppKit owner;
    // the foreground Tauri shell calls this exact bridge on its AppKit main
    // thread. Refuse rather than creating a cross-thread panel or pretending
    // an abstract web overlay is a native selection.
    if (!selection || !sxc_macos_region_picker_is_main_thread()) return SXCNativePickerRefused;
    *selection = {};

    @autoreleasepool {
        NSRect desktop = union_of_screens();
        if (NSIsEmptyRect(desktop)) return SXCNativePickerRefused;
        // AppKit window hit testing excludes an exact upper boundary. Extend
        // only the overlay so the display's top-left pixel is inside it.
        desktop = NSInsetRect(desktop, -1.0, -1.0);
        [NSApplication sharedApplication];
        SXCRegionPickerPanel* panel = [[SXCRegionPickerPanel alloc]
            initWithContentRect:desktop
                      styleMask:NSWindowStyleMaskBorderless
                        backing:NSBackingStoreBuffered
                          defer:NO];
        if (!panel) return SXCNativePickerFailure;
        panel.opaque = NO;
        panel.backgroundColor = NSColor.clearColor;
        panel.hasShadow = NO;
        // Cover the menu bar and Dock so display-edge pixels remain selectable.
        panel.level = NSStatusWindowLevel + 1;
        panel.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces
            | NSWindowCollectionBehaviorFullScreenAuxiliary;
        panel.releasedWhenClosed = NO;
        panel.contentView = [[SXCRegionPickerView alloc]
            initWithFrame:NSMakeRect(0.0, 0.0, desktop.size.width, desktop.size.height)
            desktopFrame:desktop
            result:selection];
        [panel makeKeyAndOrderFront:nil];
        if (![panel makeFirstResponder:panel.contentView]) {
            [panel orderOut:nil];
            return SXCNativePickerFailure;
        }
        [NSApp activateIgnoringOtherApps:YES];
        // Window level alone does not remove the menu bar's event hit target.
        // Hide system chrome only while this owned picker is foreground.
        const NSApplicationPresentationOptions previous = NSApp.presentationOptions;
        const NSApplicationPresentationOptions autoHide = NSApplicationPresentationAutoHideDock
            | NSApplicationPresentationAutoHideMenuBar | NSApplicationPresentationAutoHideToolbar;
        NSInteger code = SXCNativePickerRefused;
        @try {
            NSApp.presentationOptions = (previous & ~autoHide)
                | NSApplicationPresentationHideDock | NSApplicationPresentationHideMenuBar;
            code = [NSApp runModalForWindow:panel];
        } @finally {
            [panel orderOut:nil];
            NSApp.presentationOptions = previous;
        }
        if (code == SXCNativePickerPicked) return SXCNativePickerPicked;
        if (code == SXCNativePickerCancelled) return SXCNativePickerCancelled;
        return SXCNativePickerRefused;
    }
}
