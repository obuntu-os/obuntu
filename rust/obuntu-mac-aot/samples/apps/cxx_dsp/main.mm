// ObuntuDsp — Universal Objective-C++17 AppKit GUI linking embedded `Contents/Frameworks/libobuntu_dsp.dylib`
#import <Cocoa/Cocoa.h>
#import <CoreGraphics/CoreGraphics.h>
#include <array>
#include <cstdio>

extern "C" {
int obuntu_dsp_compute_spectrum(double phase, double *out_bars, int count);
const char *obuntu_dsp_engine_banner(void);
}

@interface DspView : NSView {
    double _phase;
    int _energy;
}
- (void)advancePhase;
@end

@implementation DspView

- (void)advancePhase {
    _phase += 0.22;
    [self setNeedsDisplay:YES];
}

- (void)drawRect:(NSRect)dirtyRect {
    (void)dirtyRect;
    NSRect bounds = [self bounds];
    CGContextRef ctx = [[NSGraphicsContext currentContext] CGContext];
    if (!ctx) return;

    CGContextSetRGBFillColor(ctx, 0.06, 0.08, 0.14, 1.0);
    CGContextFillRect(ctx, bounds);

    std::array<double, 32> bars{};
    _energy = obuntu_dsp_compute_spectrum(_phase, bars.data(), static_cast<int>(bars.size()));

    CGFloat pad = 32.0;
    CGFloat step = (bounds.size.width - pad * 2.0) / static_cast<CGFloat>(bars.size());
    for (size_t i = 0; i < bars.size(); ++i) {
        CGFloat frac = static_cast<CGFloat>(i) / static_cast<CGFloat>(bars.size());
        CGFloat h = 24.0 + static_cast<CGFloat>(bars[i]) * 240.0;
        CGContextSetRGBFillColor(ctx, 0.14 + 0.78 * frac, 0.84 - 0.36 * frac, 0.62 + 0.30 * (1.0 - frac), 0.96);
        CGContextFillRect(ctx, CGRectMake(pad + static_cast<CGFloat>(i) * step + 2.0, 56.0, step - 4.0, h));
    }

    NSString *title = [NSString stringWithFormat:@"%s  |  Energy: %d", obuntu_dsp_engine_banner(), _energy];
    NSMutableDictionary *attrs = [NSMutableDictionary dictionary];
    [attrs setObject:[NSFont boldSystemFontOfSize:18.0] forKey:NSFontAttributeName];
    [attrs setObject:[NSColor whiteColor] forKey:NSForegroundColorAttributeName];
    [title drawAtPoint:NSMakePoint(32.0, bounds.size.height - 46.0) withAttributes:attrs];
}

@end

@interface DspAppDelegate : NSObject <NSApplicationDelegate> {
    NSWindow *_win;
    DspView *_view;
}
@end

@implementation DspAppDelegate

- (void)applicationDidFinishLaunching:(NSNotification *)n {
    (void)n;
    NSRect r = NSMakeRect(0, 0, 640, 400);
    _win = [[NSWindow alloc] initWithContentRect:r
                                       styleMask:(NSWindowStyleMaskTitled | NSWindowStyleMaskClosable)
                                         backing:NSBackingStoreBuffered
                                           defer:NO];
    [_win setTitle:@"Obuntu C++17 + Embedded Dylib"];
    [_win center];
    _view = [[DspView alloc] initWithFrame:r];
    [_win setContentView:_view];
    [_win makeKeyAndOrderFront:nil];
    [NSTimer scheduledTimerWithTimeInterval:0.08 target:_view selector:@selector(advancePhase) userInfo:nil repeats:YES];
    std::fprintf(stderr, "[ObuntuDsp] %s active\n", obuntu_dsp_engine_banner());
}

@end

int main(int argc, const char *argv[]) {
    (void)argc; (void)argv;
    NSAutoreleasePool *pool = [[NSAutoreleasePool alloc] init];
    NSApplication *app = [NSApplication sharedApplication];
    [app setActivationPolicy:NSApplicationActivationPolicyRegular];
    DspAppDelegate *del = [[DspAppDelegate alloc] init];
    [app setDelegate:del];
    [app run];
    [pool drain];
    return 0;
}
