#import <AppKit/AppKit.h>
#import <Foundation/Foundation.h>
#import <QuartzCore/QuartzCore.h>
#import <SystemConfiguration/SystemConfiguration.h>
#import <objc/message.h>
#import <objc/runtime.h>
#include <malloc/malloc.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

/// Disables macOS heuristic AutoFill for this process only so macOS doesn't spawn
/// a companion AutoFill XPC process when inputs are focused.
void cicada_disable_autofill(void) {
    @autoreleasepool {
        [[NSUserDefaults standardUserDefaults] registerDefaults:@{
            @"NSAutoFillHeuristicControllerEnabled" : @NO,
            @"NSAutoFillRequiresTextContentTypeForOneTimeCodeOnMac" : @YES,
        }];
    }
}

/// Returns empty malloc zone pages back to macOS after closing the UI window.
void cicada_release_memory_pressure(void) {
    malloc_zone_pressure_relief(NULL, 0);
}

/// Renders and applies a state-coded Retina (`18x18pt` @2x) status bar icon from the base PNG mask:
/// - `0` = Disconnected (dimmed monochrome template)
/// - `1` = Idle / Connected without System Proxy or TUN (native macOS monochrome template)
/// - `2` = System Proxy active (vibrant Emerald Green `#30D158`, Clash 'S' equivalent)
/// - `3` = TUN active (vibrant Amber-Orange `#FF9F0A`, Clash 'T' equivalent)
/// - `4` = Both System Proxy + TUN active (Amber-Orange `C` + Emerald Green dot inside `C` opening)
void cicada_set_tray_icon_state(
    void *button_ptr,
    const uint8_t *png_bytes,
    size_t png_len,
    int state
) {
    if (!button_ptr || !png_bytes || png_len == 0 || state < 0 || state > 4) {
        return;
    }
    @autoreleasepool {
        static NSImage *cached[5] = {nil, nil, nil, nil, nil};
        NSImage *img = cached[state];
        if (!img) {
            NSData *data = [NSData dataWithBytes:png_bytes length:png_len];
            NSImage *base = [[NSImage alloc] initWithData:data];
            if (!base) {
                return;
            }
            if (state == 1) {
                [base setSize:NSMakeSize(18.0, 18.0)];
                [base setTemplate:YES];
                img = base;
            } else {
                NSBitmapImageRep *rep = [[NSBitmapImageRep alloc]
                    initWithBitmapDataPlanes:NULL
                                  pixelsWide:36
                                  pixelsHigh:36
                               bitsPerSample:8
                             samplesPerPixel:4
                                    hasAlpha:YES
                                    isPlanar:NO
                              colorSpaceName:NSCalibratedRGBColorSpace
                                 bytesPerRow:0
                                bitsPerPixel:0];
                if (!rep) {
                    return;
                }
                [rep setSize:NSMakeSize(18.0, 18.0)];
                [NSGraphicsContext saveGraphicsState];
                NSGraphicsContext *ctx = [NSGraphicsContext graphicsContextWithBitmapImageRep:rep];
                [NSGraphicsContext setCurrentContext:ctx];
                [ctx setImageInterpolation:NSImageInterpolationHigh];

                NSRect rect = NSMakeRect(0.0, 0.0, 18.0, 18.0);
                if (state == 0) {
                    [base drawInRect:rect
                            fromRect:NSZeroRect
                           operation:NSCompositingOperationSourceOver
                            fraction:0.38];
                } else {
                    [base drawInRect:rect
                            fromRect:NSZeroRect
                           operation:NSCompositingOperationSourceOver
                            fraction:1.0];
                    NSColor *tint = (state == 2)
                        ? [NSColor colorWithSRGBRed:0.188 green:0.820 blue:0.345 alpha:1.0]
                        : [NSColor colorWithSRGBRed:1.000 green:0.624 blue:0.039 alpha:1.0];
                    [tint setFill];
                    NSRectFillUsingOperation(rect, NSCompositingOperationSourceIn);

                    if (state == 4) {
                        [NSGraphicsContext saveGraphicsState];
                        [[NSGraphicsContext currentContext]
                            setCompositingOperation:NSCompositingOperationClear];
                        [[NSColor clearColor] setFill];
                        NSBezierPath *cutout =
                            [NSBezierPath bezierPathWithOvalInRect:NSMakeRect(12.0, 5.95, 6.1, 6.1)];
                        [cutout fill];
                        [NSGraphicsContext restoreGraphicsState];

                        [[NSColor colorWithSRGBRed:0.188 green:0.820 blue:0.345 alpha:1.0] setFill];
                        NSBezierPath *dot =
                            [NSBezierPath bezierPathWithOvalInRect:NSMakeRect(12.8, 6.75, 4.5, 4.5)];
                        [dot fill];
                    }
                }
                [ctx flushGraphics];
                [NSGraphicsContext restoreGraphicsState];

                img = [[NSImage alloc] initWithSize:NSMakeSize(18.0, 18.0)];
                [img addRepresentation:rep];
                [img setTemplate:(state == 0)];
            }
            cached[state] = img;
        }
        NSButton *button = (__bridge NSButton *)button_ptr;
        [button setImage:img];
    }
}

/// Dynamically switches between normal Dock+MenuBar mode (`Regular`) when the main window is open
/// and menu-bar-only background mode (`Accessory`) once the main window is closed.
void cicada_set_dock_visible(int visible, const uint8_t *fallback_icon_png, size_t fallback_icon_len) {
    @autoreleasepool {
        NSApplication *app = [NSApplication sharedApplication];
        if (!app) {
            return;
        }
        NSApplicationActivationPolicy target = visible
            ? NSApplicationActivationPolicyRegular
            : NSApplicationActivationPolicyAccessory;
        if ([app activationPolicy] != target) {
            [app setActivationPolicy:target];
        }
        if (visible) {
            static BOOL iconApplied = NO;
            if (!iconApplied && fallback_icon_png && fallback_icon_len > 0) {
                NSString *bundlePath = [[NSBundle mainBundle] bundlePath];
                if (!bundlePath || ![bundlePath hasSuffix:@".app"]) {
                    NSData *data = [NSData dataWithBytes:fallback_icon_png length:fallback_icon_len];
                    NSImage *img = [[NSImage alloc] initWithData:data];
                    if (img) {
                        [app setApplicationIconImage:img];
                    }
                }
                iconApplied = YES;
            }
            [app activateIgnoringOtherApps:YES];
        }
    }
}

void cicada_free_buffer(uint8_t *ptr) {
    if (ptr) {
        free(ptr);
    }
}

/// Reads active macOS system proxy state directly from SystemConfiguration dynamic store
/// without spawning `networksetup` subprocesses (< 0.05ms, zero forks).
int cicada_is_system_proxy_enabled(void) {
    @autoreleasepool {
        CFDictionaryRef proxies = SCDynamicStoreCopyProxies(NULL);
        if (!proxies) {
            return -1;
        }
        BOOL enabled = NO;
        const CFStringRef keys[] = {
            kSCPropNetProxiesHTTPEnable,
            kSCPropNetProxiesHTTPSEnable,
            kSCPropNetProxiesSOCKSEnable,
        };
        for (size_t i = 0; i < 3; i++) {
            CFNumberRef num = (CFNumberRef)CFDictionaryGetValue(proxies, keys[i]);
            int val = 0;
            if (num && CFGetTypeID(num) == CFNumberGetTypeID()
                && CFNumberGetValue(num, kCFNumberIntType, &val) && val != 0) {
                enabled = YES;
                break;
            }
        }
        CFRelease(proxies);
        return enabled ? 1 : 0;
    }
}

/// Extracts a macOS app bundle icon as straight (unpremultiplied) RGBA8 bytes at `size_px x size_px`,
/// skipping redundant PNG compression and subsequent Rust-side PNG decoding.
int cicada_extract_app_icon_rgba(
    const char *app_path,
    uint32_t size_px,
    uint8_t **out_rgba,
    size_t *out_len
) {
    if (!app_path || !out_rgba || !out_len || size_px == 0 || size_px > 512) {
        return -1;
    }
    *out_rgba = NULL;
    *out_len = 0;
    @autoreleasepool {
        NSString *nsPath = [NSString stringWithUTF8String:app_path];
        if (!nsPath) {
            return -2;
        }
        NSImage *icon = [[NSWorkspace sharedWorkspace] iconForFile:nsPath];
        if (!icon) {
            return -3;
        }
        NSInteger bytesPerRow = (NSInteger)size_px * 4;
        NSBitmapImageRep *rep = [[NSBitmapImageRep alloc]
            initWithBitmapDataPlanes:NULL
                          pixelsWide:(NSInteger)size_px
                          pixelsHigh:(NSInteger)size_px
                       bitsPerSample:8
                     samplesPerPixel:4
                            hasAlpha:YES
                            isPlanar:NO
                      colorSpaceName:NSCalibratedRGBColorSpace
                         bytesPerRow:bytesPerRow
                        bitsPerPixel:32];
        if (!rep) {
            return -4;
        }
        [rep setSize:NSMakeSize((CGFloat)size_px, (CGFloat)size_px)];
        [NSGraphicsContext saveGraphicsState];
        NSGraphicsContext *ctx = [NSGraphicsContext graphicsContextWithBitmapImageRep:rep];
        [NSGraphicsContext setCurrentContext:ctx];
        [ctx setImageInterpolation:NSImageInterpolationHigh];
        [icon drawInRect:NSMakeRect(0, 0, (CGFloat)size_px, (CGFloat)size_px)
                fromRect:NSZeroRect
               operation:NSCompositingOperationSourceOver
                fraction:1.0];
        [ctx flushGraphics];
        [NSGraphicsContext restoreGraphicsState];

        unsigned char *src = [rep bitmapData];
        if (!src) {
            return -5;
        }
        size_t len = (size_t)size_px * (size_t)size_px * 4u;
        uint8_t *buf = (uint8_t *)malloc(len);
        if (!buf) {
            return -6;
        }
        memcpy(buf, src, len);
        if ((rep.bitmapFormat & NSBitmapFormatAlphaNonpremultiplied) == 0) {
            for (size_t i = 0; i < len; i += 4) {
                uint8_t a = buf[i + 3];
                if (a > 0 && a < 255) {
                    unsigned r = ((unsigned)buf[i] * 255u + (unsigned)(a >> 1)) / (unsigned)a;
                    unsigned g = ((unsigned)buf[i + 1] * 255u + (unsigned)(a >> 1)) / (unsigned)a;
                    unsigned b = ((unsigned)buf[i + 2] * 255u + (unsigned)(a >> 1)) / (unsigned)a;
                    buf[i]     = (uint8_t)(r > 255u ? 255u : r);
                    buf[i + 1] = (uint8_t)(g > 255u ? 255u : g);
                    buf[i + 2] = (uint8_t)(b > 255u ? 255u : b);
                }
            }
        }
        *out_rgba = buf;
        *out_len = len;
        return 0;
    }
}

/// Extracts a macOS app bundle icon as PNG bytes at `size_px x size_px`.
int cicada_extract_app_icon_png(
    const char *app_path,
    uint32_t size_px,
    uint8_t **out_png,
    size_t *out_len
) {
    if (!app_path || !out_png || !out_len || size_px == 0) {
        return -1;
    }
    *out_png = NULL;
    *out_len = 0;
    @autoreleasepool {
        NSString *nsPath = [NSString stringWithUTF8String:app_path];
        if (!nsPath) {
            return -2;
        }
        NSImage *icon = [[NSWorkspace sharedWorkspace] iconForFile:nsPath];
        if (!icon) {
            return -3;
        }
        NSBitmapImageRep *rep = [[NSBitmapImageRep alloc]
            initWithBitmapDataPlanes:NULL
                          pixelsWide:(NSInteger)size_px
                          pixelsHigh:(NSInteger)size_px
                       bitsPerSample:8
                     samplesPerPixel:4
                            hasAlpha:YES
                            isPlanar:NO
                      colorSpaceName:NSCalibratedRGBColorSpace
                         bytesPerRow:0
                        bitsPerPixel:0];
        if (!rep) {
            return -4;
        }
        [rep setSize:NSMakeSize((CGFloat)size_px, (CGFloat)size_px)];
        [NSGraphicsContext saveGraphicsState];
        NSGraphicsContext *ctx = [NSGraphicsContext graphicsContextWithBitmapImageRep:rep];
        [NSGraphicsContext setCurrentContext:ctx];
        [ctx setImageInterpolation:NSImageInterpolationHigh];
        [icon drawInRect:NSMakeRect(0, 0, (CGFloat)size_px, (CGFloat)size_px)
                fromRect:NSZeroRect
               operation:NSCompositingOperationSourceOver
                fraction:1.0];
        [ctx flushGraphics];
        [NSGraphicsContext restoreGraphicsState];

        NSData *png = [rep representationUsingType:NSBitmapImageFileTypePNG properties:@{}];
        if (!png || [png length] == 0) {
            return -5;
        }
        size_t len = [png length];
        uint8_t *buf = (uint8_t *)malloc(len);
        if (!buf) {
            return -6;
        }
        memcpy(buf, [png bytes], len);
        *out_png = buf;
        *out_len = len;
        return 0;
    }
}

int cicada_open_path(const char *path) {
    if (!path) {
        return -1;
    }
    @autoreleasepool {
        NSString *nsPath = [NSString stringWithUTF8String:path];
        if (!nsPath) {
            return -2;
        }
        NSURL *url = [NSURL fileURLWithPath:nsPath];
        return [[NSWorkspace sharedWorkspace] openURL:url] ? 0 : -3;
    }
}

int cicada_copy_text(const char *utf8) {
    if (!utf8) {
        return -1;
    }
    @autoreleasepool {
        NSString *str = [NSString stringWithUTF8String:utf8];
        if (!str) {
            return -2;
        }
        NSPasteboard *pb = [NSPasteboard generalPasteboard];
        [pb clearContents];
        return [pb setString:str forType:NSPasteboardTypeString] ? 0 : -3;
    }
}

/// Ensures first mouse click triggers controls immediately even when a window/popover is inactive.
void cicada_enable_first_mouse(void *ns_view_ptr) {
    if (!ns_view_ptr) {
        return;
    }
    @autoreleasepool {
        NSView *view = (__bridge NSView *)ns_view_ptr;
        NSWindow *window = [view window];
        if (window) {
            [window setAcceptsMouseMovedEvents:YES];
        }
    }
}

/// Synchronizes NSWindow appearance (`0` = System, `1` = Light Aqua, `2` = Dark Aqua).
void cicada_set_window_appearance(void *ns_view_ptr, int theme_mode) {
    if (!ns_view_ptr) {
        return;
    }
    @autoreleasepool {
        NSView *view = (__bridge NSView *)ns_view_ptr;
        NSWindow *window = [view window];
        if (!window) {
            return;
        }
        if (theme_mode == 1) {
            window.appearance = [NSAppearance appearanceNamed:NSAppearanceNameAqua];
        } else if (theme_mode == 2) {
            window.appearance = [NSAppearance appearanceNamed:NSAppearanceNameDarkAqua];
        } else {
            window.appearance = nil;
        }
    }
}

/// Sets whole-window opacity (`NSWindow.alphaValue`), clamped to `[0.20, 1.0]` so the window
/// never becomes invisible or unclickable.
void cicada_set_window_opacity(void *ns_view_ptr, double alpha) {
    if (!ns_view_ptr) {
        return;
    }
    if (alpha < 0.20) {
        alpha = 0.20;
    }
    if (alpha > 1.0) {
        alpha = 1.0;
    }
    @autoreleasepool {
        NSView *view = (__bridge NSView *)ns_view_ptr;
        NSWindow *window = [view window];
        if (!window) {
            return;
        }
        [window setAlphaValue:(CGFloat)alpha];
    }
}

/// Configures the floating tray popover window with continuous rounded corners and subtle shadow.
void cicada_configure_popover_window(void *ns_view_ptr, double corner_radius) {
    if (!ns_view_ptr) {
        return;
    }
    @autoreleasepool {
        NSView *winitView = (__bridge NSView *)ns_view_ptr;
        NSWindow *window = [winitView window];
        if (!window) {
            return;
        }
        [window setOpaque:NO];
        [window setBackgroundColor:[NSColor clearColor]];
        [window setStyleMask:NSWindowStyleMaskBorderless];
        [window setLevel:NSStatusWindowLevel];
        [window setHasShadow:YES];
        [window setCollectionBehavior:NSWindowCollectionBehaviorCanJoinAllSpaces
                                    | NSWindowCollectionBehaviorFullScreenAuxiliary
                                    | NSWindowCollectionBehaviorTransient
                                    | NSWindowCollectionBehaviorIgnoresCycle];
        winitView.wantsLayer = YES;
        if (winitView.layer && corner_radius > 0.0) {
            winitView.layer.cornerRadius = (CGFloat)corner_radius;
            winitView.layer.cornerCurve = kCACornerCurveContinuous;
            winitView.layer.masksToBounds = YES;
        }
        [window invalidateShadow];
        [NSApp activateIgnoringOtherApps:YES];
        [window makeKeyAndOrderFront:nil];
    }
}

/// Computes top-left logical coordinates to center a popover of size (`pop_w`, `pop_h`)
/// directly beneath the given NSStatusBarButton window, clamped to its screen visibleFrame.
int cicada_status_button_popover_origin(
    void *button_ptr,
    double pop_w,
    double pop_h,
    double *out_x,
    double *out_y
) {
    if (!button_ptr || !out_x || !out_y) {
        return -1;
    }
    @autoreleasepool {
        NSView *btn = (__bridge NSView *)button_ptr;
        NSWindow *btnWin = [btn window];
        if (!btnWin) {
            return -2;
        }
        NSRect screenRect = [btnWin convertRectToScreen:[btn convertRect:btn.bounds toView:nil]];
        NSScreen *screen = [btnWin screen] ?: [NSScreen mainScreen];
        if (!screen) {
            return -3;
        }
        // Global top-left origin corresponds to primary screen's maxY.
        NSScreen *primary = [[NSScreen screens] firstObject] ?: screen;
        CGFloat primaryMaxY = NSMaxY(primary.frame);
        NSRect vis = screen.visibleFrame;

        double targetX = NSMidX(screenRect) - pop_w * 0.5;
        double minX = NSMinX(vis) + 8.0;
        double maxX = NSMaxX(vis) - pop_w - 8.0;
        if (maxX >= minX) {
            if (targetX < minX) targetX = minX;
            if (targetX > maxX) targetX = maxX;
        }

        double bottomEdgeY = primaryMaxY - NSMinY(screenRect);
        double targetY = bottomEdgeY + 6.0;
        double visTopY = primaryMaxY - NSMaxY(vis);
        double visBotY = primaryMaxY - NSMinY(vis);
        if (targetY < visTopY + 4.0) targetY = visTopY + 4.0;
        if (targetY + pop_h > visBotY - 8.0) targetY = visBotY - pop_h - 8.0;

        *out_x = targetX;
        *out_y = targetY;
        return 0;
    }
}

static NSView *cicada_passthrough_hit_test(id self, SEL _cmd, NSPoint point) {
    (void)self;
    (void)_cmd;
    (void)point;
    return nil;
}

static Class cicada_glass_backdrop_class(void) {
    static Class cls = Nil;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        Class base = NSClassFromString(@"NSGlassEffectView");
        if (!base) {
            return;
        }
        Class sub = objc_allocateClassPair(base, "CicadaGlassBackdropView", 0);
        if (!sub) {
            return;
        }
        Method m = class_getInstanceMethod(base, @selector(hitTest:));
        const char *types = m ? method_getTypeEncoding(m) : "@@:{CGPoint=dd}";
        class_addMethod(sub, @selector(hitTest:), (IMP)cicada_passthrough_hit_test, types);
        objc_registerClassPair(sub);
        cls = sub;
    });
    return cls;
}

@interface CicadaVisualEffectBackdropView : NSVisualEffectView
@end

@implementation CicadaVisualEffectBackdropView
- (NSView *)hitTest:(NSPoint)point {
    (void)point;
    return nil;
}
@end

/// Applies or cleanly removes native macOS 26 Liquid Glass (`NSGlassEffectView`) behind the
/// softbuffer layer (falling back to `NSVisualEffectView` on macOS 14–15) without replacing
/// winit's `window.contentView`.
void cicada_apply_window_material(void *ns_view_ptr, int enable_glass, double corner_radius) {
    if (!ns_view_ptr) {
        return;
    }
    @autoreleasepool {
        NSView *winitView = (__bridge NSView *)ns_view_ptr;
        NSWindow *window = [winitView window];
        if (!window) {
            return;
        }
        static const void *kGlassInstalledKey = &kGlassInstalledKey;
        NSView *existing = objc_getAssociatedObject(window, kGlassInstalledKey);

        if (!enable_glass) {
            if (existing) {
                [existing removeFromSuperview];
                objc_setAssociatedObject(window, kGlassInstalledKey, nil, OBJC_ASSOCIATION_ASSIGN);
            }
            if (corner_radius <= 0.0) {
                [window setOpaque:YES];
                [window setHasShadow:YES];
                [window invalidateShadow];
            }
            return;
        }

        if (existing) {
            if (existing.layer) {
                existing.layer.zPosition = -1000.0;
            }
            return;
        }

        [window setOpaque:NO];
        [window setBackgroundColor:[NSColor clearColor]];
        if (corner_radius > 0.0) {
            [window setStyleMask:NSWindowStyleMaskBorderless];
            winitView.wantsLayer = YES;
            if (winitView.layer) {
                winitView.layer.cornerRadius = (CGFloat)corner_radius;
                winitView.layer.cornerCurve = kCACornerCurveContinuous;
                winitView.layer.masksToBounds = YES;
            }
        }

        NSView *backdrop = nil;
        BOOL using_liquid_glass = NO;
        Class glassCls = cicada_glass_backdrop_class();
        if (glassCls != Nil) {
            NSView *glass = [[glassCls alloc] initWithFrame:winitView.bounds];
            SEL selStyle = NSSelectorFromString(@"setStyle:");
            if ([glass respondsToSelector:selStyle]) {
                ((void (*)(id, SEL, NSInteger))(void *)objc_msgSend)(glass, selStyle, 0);
            }
            SEL selCornerRadius = NSSelectorFromString(@"setCornerRadius:");
            if ([glass respondsToSelector:selCornerRadius]) {
                ((void (*)(id, SEL, CGFloat))(void *)objc_msgSend)(
                    glass, selCornerRadius, (CGFloat)corner_radius);
            }
            glass.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
            glass.wantsLayer = YES;
            if (corner_radius > 0.0 && glass.layer) {
                glass.layer.cornerCurve = kCACornerCurveContinuous;
            }
            backdrop = glass;
            using_liquid_glass = YES;
        }
        if (!backdrop) {
            CicadaVisualEffectBackdropView *fx =
                [[CicadaVisualEffectBackdropView alloc] initWithFrame:winitView.bounds];
            fx.material = NSVisualEffectMaterialPopover;
            fx.blendingMode = NSVisualEffectBlendingModeBehindWindow;
            fx.state = NSVisualEffectStateActive;
            fx.wantsLayer = YES;
            if (corner_radius > 0.0 && fx.layer) {
                fx.layer.cornerRadius = (CGFloat)corner_radius;
                fx.layer.cornerCurve = kCACornerCurveContinuous;
                fx.layer.masksToBounds = YES;
            }
            fx.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
            backdrop = fx;
        }

        if (corner_radius > 0.0) {
            [window setHasShadow:!(using_liquid_glass)];
        }
        [winitView addSubview:backdrop positioned:NSWindowBelow relativeTo:nil];
        if (backdrop.layer) {
            backdrop.layer.zPosition = -1000.0;
        }
        [window invalidateShadow];
        objc_setAssociatedObject(window, kGlassInstalledKey, backdrop, OBJC_ASSOCIATION_ASSIGN);
    }
}

/// Reads exact macOS traffic light button geometry in top-left window logical points so
/// the sidebar top row centerline aligns pixel-for-pixel with the 3 circle centers.
int cicada_titlebar_metrics(
    void *ns_view_ptr,
    double *out_left,
    double *out_center_y,
    double *out_height
) {
    if (!ns_view_ptr || !out_left || !out_center_y || !out_height) {
        return -1;
    }
    @autoreleasepool {
        NSView *view = (__bridge NSView *)ns_view_ptr;
        NSWindow *window = [view window];
        if (!window) {
            return -2;
        }
        NSWindowStyleMask mask = window.styleMask;
        if ((mask & NSWindowStyleMaskFullScreen) != 0) {
            *out_left = 0.0;
            *out_center_y = 14.0;
            *out_height = 28.0;
            return 0;
        }
        NSButton *closeBtn = [window standardWindowButton:NSWindowCloseButton];
        NSButton *zoomBtn = [window standardWindowButton:NSWindowZoomButton];
        if (!closeBtn || !zoomBtn || closeBtn.isHidden) {
            return -3;
        }
        NSRect closeInView = [closeBtn convertRect:closeBtn.bounds toView:view];
        NSRect zoomInView = [zoomBtn convertRect:zoomBtn.bounds toView:view];
        // Note: `view` may be unflipped (origin bottom-left). Convert to top-left offset.
        double viewH = NSHeight(view.bounds);
        double centerFromTop = view.isFlipped ? NSMidY(closeInView) : (viewH - NSMidY(closeInView));
        double rightEdge = NSMaxX(zoomInView);
        double leftMargin = NSMinX(closeInView);
        *out_left = rightEdge + (leftMargin > 0.0 ? leftMargin : 12.0);
        *out_center_y = centerFromTop;
        *out_height = centerFromTop * 2.0;
        return 0;
    }
}
