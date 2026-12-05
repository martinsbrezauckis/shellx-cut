// AppKit view for the foreground region picker; included only by macos_region_picker.mm.
#pragma once

@interface SXCRegionPickerView : NSView

- (instancetype)initWithFrame:(NSRect)frame
                  desktopFrame:(NSRect)desktop_frame
                        result:(SXCNativePickerSelection*)result;

@end

@implementation SXCRegionPickerView {
    NSRect _desktopFrame;
    NSPoint _dragAnchor;
    NSRect _selection;
    NSScreen* _selectedScreen;
    NSRect _selectedScreenFrame;
    uint32_t _selectedDisplayId;
    uint32_t _selectedModeId;
    uint32_t _parentWidth;
    uint32_t _parentHeight;
    SXCNativePickerSelection _crop;
    SXCNativePickerSelection* _result;
    BOOL _dragging;
    BOOL _selectionRefused;
    BOOL _topologyChanged;
}

- (instancetype)initWithFrame:(NSRect)frame
                  desktopFrame:(NSRect)desktop_frame
                        result:(SXCNativePickerSelection*)result {
    self = [super initWithFrame:frame];
    if (!self) return nil;
    _desktopFrame = desktop_frame;
    _result = result;
    self.wantsLayer = YES;
    return self;
}

- (BOOL)acceptsFirstResponder { return YES; }

- (NSPoint)globalPointForEvent:(NSEvent*)event {
    return [self.window convertPointToScreen:event.locationInWindow];
}

- (NSRect)localRect:(NSRect)global {
    return NSOffsetRect(global, -_desktopFrame.origin.x, -_desktopFrame.origin.y);
}

- (BOOL)hasSelection {
    return _selectedScreen && _crop.width >= kMinimumPhysicalExtent
        && _crop.height >= kMinimumPhysicalExtent;
}

- (BOOL)selectionScreenIsCurrent {
    if (!_selectedScreen || !_selectedDisplayId) return NO;
    for (NSScreen* screen in [NSScreen screens]) {
        uint32_t displayId = 0, width = 0, height = 0;
        if (screen_geometry(screen, &displayId, &width, &height)
            && displayId == _selectedDisplayId) {
            return NSEqualRects(screen.frame, _selectedScreenFrame)
                && width == _parentWidth && height == _parentHeight
                && display_mode_id(displayId) == _selectedModeId;
        }
    }
    return NO;
}

- (BOOL)selectScreen:(NSScreen*)screen {
    uint32_t displayId = 0, width = 0, height = 0;
    if (!screen_geometry(screen, &displayId, &width, &height)) return NO;
    uint32_t modeId = display_mode_id(displayId);
    if (!modeId) return NO;
    _selectedScreen = screen;
    _selectedScreenFrame = screen.frame;
    _selectedDisplayId = displayId;
    _selectedModeId = modeId;
    _parentWidth = width;
    _parentHeight = height;
    _crop = {};
    return YES;
}

- (NSRect)alignedSelectionRect {
    NSRect backing = [_selectedScreen convertRectToBacking:_selectedScreenFrame];
    NSRect selected = NSMakeRect(
        NSMinX(backing) + _crop.left,
        NSMinY(backing) + _parentHeight - _crop.top - _crop.height,
        _crop.width, _crop.height);
    return [_selectedScreen convertRectFromBacking:selected];
}

- (NSString*)visibleCropSize {
    return [NSString stringWithFormat:@"%u × %u px", _crop.width, _crop.height];
}

- (BOOL)updateSelectionFromRect:(NSRect)proposed {
    if (![self selectionScreenIsCurrent]) { _crop = {}; _topologyChanged = YES; return NO; }
    NSRect parent = [_selectedScreen convertRectToBacking:_selectedScreenFrame];
    NSRect selected = [_selectedScreen convertRectToBacking:proposed];
    uint32_t left = 0, top = 0, width = 0, height = 0;
    if (!even_range(NSMinX(selected) - NSMinX(parent), NSMaxX(selected) - NSMinX(parent),
                    _parentWidth, &left, &width)
        || !even_range(_parentHeight - (NSMaxY(selected) - NSMinY(parent)),
                       _parentHeight - (NSMinY(selected) - NSMinY(parent)),
                       _parentHeight, &top, &height)) { _crop = {}; return NO; }
    _crop = {_selectedDisplayId, left, top, width, height, _parentWidth, _parentHeight};
    _selection = [self alignedSelectionRect];
    _topologyChanged = NO;
    return YES;
}

- (void)selectKeyboardRegion {
    NSArray<NSScreen*>* screens = [NSScreen screens];
    if (screens.count == 0) { NSBeep(); return; }
    NSUInteger next = 0;
    if (_selectedDisplayId) {
        for (NSUInteger i = 0; i < screens.count; ++i) {
            uint32_t displayId = 0, width = 0, height = 0;
            if (screen_geometry(screens[i], &displayId, &width, &height)
                && displayId == _selectedDisplayId) { next = (i + 1) % screens.count; break; }
        }
    }
    if (![self selectScreen:screens[next]]) { NSBeep(); return; }
    _crop = {_selectedDisplayId,
             ((_parentWidth - kMinimumPhysicalExtent) / 4) * 2,
             ((_parentHeight - kMinimumPhysicalExtent) / 4) * 2,
             kMinimumPhysicalExtent, kMinimumPhysicalExtent, _parentWidth, _parentHeight};
    _selection = [self alignedSelectionRect];
    _selectionRefused = NO;
    _topologyChanged = NO;
    [self setNeedsDisplay:YES];
}

- (void)mouseDown:(NSEvent*)event {
    NSPoint point = [self globalPointForEvent:event];
    NSScreen* screen = screen_for_point(point);
    if (!screen) {
        NSBeep();
        return;
    }
    if (![self selectScreen:screen]) { NSBeep(); return; }
    _dragAnchor = point;
    _selection = NSZeroRect;
    _dragging = YES;
    _selectionRefused = NO;
    _topologyChanged = NO;
    [self setNeedsDisplay:YES];
}

- (void)mouseDragged:(NSEvent*)event {
    if (!_dragging || !_selectedScreen) return;
    _selectionRefused = ![self updateSelectionFromRect:normalized_clamped_rect(
        _dragAnchor, [self globalPointForEvent:event], _selectedScreenFrame)];
    [self setNeedsDisplay:YES];
}

- (void)mouseUp:(NSEvent*)event {
    if (!_dragging || !_selectedScreen) return;
    _selectionRefused = ![self updateSelectionFromRect:normalized_clamped_rect(
        _dragAnchor, [self globalPointForEvent:event], _selectedScreenFrame)];
    _dragging = NO;
    [self setNeedsDisplay:YES];
}

- (void)adjustSelectionForKey:(unsigned short)keyCode resize:(BOOL)resize {
    if (![self hasSelection] || ![self selectionScreenIsCurrent]) {
        _selectionRefused = YES;
        _topologyChanged = _selectedDisplayId && ![self selectionScreenIsCurrent];
        NSBeep();
        [self setNeedsDisplay:YES];
        return;
    }
    SXCNativePickerSelection next = _crop;
    const uint32_t step = kKeyboardPhysicalStep;
    if (resize) {
        switch (keyCode) {
            case 123: if (next.width > kMinimumPhysicalExtent) next.width -= step; break;
            case 124: if (uint64_t(next.left) + next.width + step <= _parentWidth) next.width += step; break;
            case 125: if (next.height > kMinimumPhysicalExtent) { next.top += step; next.height -= step; } break;
            case 126: if (next.top >= step) { next.top -= step; next.height += step; } break;
        }
    } else {
        switch (keyCode) {
            case 123: if (next.left >= step) next.left -= step; break;
            case 124: if (uint64_t(next.left) + next.width + step <= _parentWidth) next.left += step; break;
            case 125: if (uint64_t(next.top) + next.height + step <= _parentHeight) next.top += step; break;
            case 126: if (next.top >= step) next.top -= step; break;
        }
    }
    _crop = next;
    _selection = [self alignedSelectionRect];
    _selectionRefused = NO;
    _topologyChanged = NO;
    [self setNeedsDisplay:YES];
}

- (BOOL)writeResult {
    if (!_result || ![self hasSelection]) return NO;
    if (![self selectionScreenIsCurrent]) { _topologyChanged = YES; return NO; }
    *_result = _crop;
    return YES;
}

- (void)keyDown:(NSEvent*)event {
    const unsigned short keyCode = event.keyCode;
    if (keyCode == 48) { [self selectKeyboardRegion]; return; }  // Tab
    if (keyCode == 53) {  // Escape
        [NSApp stopModalWithCode:SXCNativePickerCancelled];
        return;
    }
    if (keyCode == 36 || keyCode == 76) {  // Return / keypad Enter
        if ([self writeResult]) {
            [NSApp stopModalWithCode:SXCNativePickerPicked];
        } else {
            _selectionRefused = YES;
            NSBeep();
            [self setNeedsDisplay:YES];
        }
        return;
    }
    if (keyCode < 123 || keyCode > 126) {
        [super keyDown:event];
        return;
    }
    [self adjustSelectionForKey:keyCode resize:(event.modifierFlags & NSEventModifierFlagShift) != 0];
}

- (void)drawRect:(NSRect)dirtyRect {
    (void)dirtyRect;
    [[NSColor colorWithCalibratedWhite:0.0 alpha:0.48] setFill];
    NSRectFill(self.bounds);

    NSDictionary* helpAttributes = @{
        NSFontAttributeName: [NSFont systemFontOfSize:16.0 weight:NSFontWeightMedium],
        NSForegroundColorAttributeName: NSColor.whiteColor,
    };
    [@"Drag or press Tab to choose a display  •  Enter confirms  •  Escape cancels  •  arrows move  •  Shift-arrows resize"
        drawAtPoint:NSMakePoint(28.0, NSHeight(self.bounds) - 70.0)
        withAttributes:helpAttributes];

    if (![self hasSelection]) {
        if (_selectionRefused) {
            NSString* problem = _topologyChanged
                ? @"The display changed. Press Tab or drag to choose the area again."
                : @"Choose at least 32 × 32 pixels on one display, then press Enter.";
            [problem drawAtPoint:NSMakePoint(28.0, NSHeight(self.bounds) - 98.0)
                 withAttributes:@{NSFontAttributeName: [NSFont systemFontOfSize:14.0],
                                  NSForegroundColorAttributeName: NSColor.systemRedColor}];
        }
        return;
    }
    NSRect local = [self localRect:_selection];
    NSRectFillUsingOperation(local, NSCompositingOperationClear);
    NSColor* border = _selectionRefused ? NSColor.systemRedColor : NSColor.systemBlueColor;
    [border setStroke];
    NSFrameRectWithWidth(local, 3.0);
    NSString* status = _selectionRefused
        ? (_topologyChanged ? @"The display changed. Press Tab or drag to choose again."
                            : @"Choose at least 32 × 32 pixels, then press Enter.")
        : [NSString stringWithFormat:@"%@  •  Enter uses this area", [self visibleCropSize]];
    NSDictionary* statusAttributes = @{
        NSFontAttributeName: [NSFont systemFontOfSize:14.0 weight:NSFontWeightSemibold],
        NSForegroundColorAttributeName: _selectionRefused ? NSColor.systemRedColor : NSColor.whiteColor,
    };
    NSRect screen = NSInsetRect([self localRect:_selectedScreenFrame], 8.0, 8.0);
    NSSize labelSize = [status sizeWithAttributes:statusAttributes];
    NSPoint label = NSMakePoint(
        std::max(NSMinX(screen), std::min(NSMinX(local), NSMaxX(screen) - labelSize.width)),
        std::max(NSMinY(screen), std::min(NSMaxY(local) + 8.0, NSMaxY(screen) - labelSize.height)));
    [[NSColor colorWithCalibratedWhite:0.0 alpha:0.85] setFill];
    [[NSBezierPath bezierPathWithRoundedRect:NSInsetRect((NSRect){label, labelSize}, -6.0, -4.0)
                                   xRadius:4.0 yRadius:4.0] fill];
    [status drawAtPoint:label withAttributes:statusAttributes];
}

@end
