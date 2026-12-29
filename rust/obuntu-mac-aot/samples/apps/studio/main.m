// ObuntuStudio — Real Universal (arm64 + x86_64) Objective-C AppKit GUI Application
// Built 100% Apple-free on Linux/Windows using ObuntuMacOSX.sdk + obuntu-mac-build.

#import <Cocoa/Cocoa.h>
#import <CoreGraphics/CoreGraphics.h>
#import <QuartzCore/QuartzCore.h>
#include <math.h>
#include <stdio.h>

#if defined(__arm64__) || defined(__aarch64__)
#define OBUNTU_ARCH_LABEL "Apple Silicon (arm64)"
#else
#define OBUNTU_ARCH_LABEL "Intel (x86_64)"
#endif

@interface StudioCanvasView : NSView {
    NSInteger _tick;
    double _sliderVal;
    NSString *_httpStatus;
}
- (void)setTick:(NSInteger)tick;
- (void)setSliderValue:(double)v;
- (void)setHttpStatus:(NSString *)status;
@end

@implementation StudioCanvasView

- (void)setTick:(NSInteger)tick {
    _tick = tick;
    [self setNeedsDisplay:YES];
}

- (void)setSliderValue:(double)v {
    _sliderVal = v;
    [self setNeedsDisplay:YES];
}

- (void)setHttpStatus:(NSString *)status {
    if (_httpStatus) {
        [_httpStatus release];
    }
    _httpStatus = [status retain];
    [self setNeedsDisplay:YES];
}

- (void)drawRect:(NSRect)dirtyRect {
    (void)dirtyRect;
    NSRect bounds = [self bounds];
    CGContextRef ctx = [[NSGraphicsContext currentContext] CGContext];
    if (!ctx) {
        return;
    }

    // 1. Rich CoreGraphics linear gradient backdrop
    CGColorSpaceRef cs = CGColorSpaceCreateDeviceRGB();
    CGColorRef c0 = CGColorCreateGenericRGB(0.07, 0.09, 0.16, 1.0);
    CGColorRef c1 = CGColorCreateGenericRGB(0.13, 0.19, 0.30, 1.0);
    NSArray *stops = [NSArray arrayWithObjects:(id)c0, (id)c1, nil];
    const CGFloat locs[2] = { 0.0, 1.0 };
    CGGradientRef grad = CGGradientCreateWithColors(cs, (CFArrayRef)stops, locs);
    CGContextDrawLinearGradient(
        ctx, grad,
        CGPointMake(0, 0),
        CGPointMake(bounds.size.width, bounds.size.height),
        kCGGradientDrawsBeforeStartLocation | kCGGradientDrawsAfterEndLocation
    );
    CFRelease(grad);
    CGColorRelease(c0);
    CGColorRelease(c1);
    CGColorSpaceRelease(cs);

    // 2. Elevated card surface via NSBezierPath
    [[NSColor colorWithRed:0.12 green:0.15 blue:0.24 alpha:0.92] setFill];
    NSBezierPath *card = [NSBezierPath bezierPathWithRoundedRect:NSMakeRect(24, 96, bounds.size.width - 48, 250)
                                                         xRadius:16
                                                         yRadius:16];
    [card fill];

    [[NSColor colorWithRed:0.28 green:0.54 blue:0.96 alpha:0.75] setStroke];
    [card setLineWidth:2.0];
    [card stroke];

    // 3. Animated CoreGraphics spectrum bars + smooth sine wave
    double phase = (double)_tick * 0.25 + _sliderVal * 0.05;
    int bars = 24;
    CGFloat startX = 48.0;
    CGFloat barAreaW = bounds.size.width - 96.0;
    CGFloat step = barAreaW / (CGFloat)bars;
    for (int i = 0; i < bars; i++) {
        double v = 0.5 + 0.45 * sin(phase + (double)i * 0.42);
        CGFloat h = 24.0 + (CGFloat)(v * 110.0);
        CGFloat r = 0.18 + 0.65 * ((CGFloat)i / (CGFloat)bars);
        CGFloat g = 0.72 - 0.28 * ((CGFloat)i / (CGFloat)bars);
        CGFloat b = 0.96;
        CGContextSetRGBFillColor(ctx, r, g, b, 0.92);
        CGContextFillRect(ctx, CGRectMake(startX + (CGFloat)i * step + 3.0, 120.0, step - 6.0, h));
    }

    // Vector polyline waveform overlay
    CGContextSetRGBStrokeColor(ctx, 1.0, 0.85, 0.35, 0.95);
    CGContextSetLineWidth(ctx, 3.0);
    CGContextBeginPath(ctx);
    for (int s = 0; s <= 48; s++) {
        CGFloat t = (CGFloat)s / 48.0;
        CGFloat x = startX + t * barAreaW;
        CGFloat y = 268.0 + 36.0 * sin(phase * 1.4 + t * 6.2831853 * 2.0);
        if (s == 0) {
            CGContextMoveToPoint(ctx, x, y);
        } else {
            CGContextAddLineToPoint(ctx, x, y);
        }
    }
    CGContextStrokePath(ctx);

    // Accent status orb
    CGContextSetRGBFillColor(ctx, 0.22, 0.90, 0.56, 1.0);
    CGContextFillEllipseInRect(ctx, CGRectMake(bounds.size.width - 68.0, bounds.size.height - 64.0, 26.0, 26.0));

    // 4. Styled NSAttributedString typography
    NSString *headline = @"Obuntu Studio — Apple-Free Native macOS App";
    NSMutableAttributedString *attrTitle = [[NSMutableAttributedString alloc] initWithString:headline];
    [attrTitle addAttribute:NSFontAttributeName
                      value:[NSFont boldSystemFontOfSize:22.0]
                      range:NSMakeRange(0, [headline length])];
    [attrTitle addAttribute:NSForegroundColorAttributeName
                      value:[NSColor whiteColor]
                      range:NSMakeRange(0, [headline length])];
    [attrTitle drawAtPoint:NSMakePoint(28.0, bounds.size.height - 54.0)];
    [attrTitle release];

    NSString *sub = [NSString stringWithFormat:@"Arch: %s  |  Timer Tick: %ld  |  HTTP: %@",
                     OBUNTU_ARCH_LABEL,
                     (long)_tick,
                     _httpStatus ? _httpStatus : @"checking..."];
    NSMutableDictionary *subAttrs = [NSMutableDictionary dictionary];
    [subAttrs setObject:[NSFont systemFontOfSize:13.0] forKey:NSFontAttributeName];
    [subAttrs setObject:[NSColor colorWithRed:0.74 green:0.84 blue:0.98 alpha:1.0] forKey:NSForegroundColorAttributeName];
    [sub drawAtPoint:NSMakePoint(28.0, bounds.size.height - 82.0) withAttributes:subAttrs];
}

@end

@interface StudioAppDelegate : NSObject <NSApplicationDelegate> {
    NSWindow *_window;
    StudioCanvasView *_canvas;
    NSTextField *_statusLabel;
    NSProgressIndicator *_progress;
    NSTimer *_timer;
    NSInteger _tick;
}
- (void)onTimer:(NSTimer *)timer;
- (void)onSliderChanged:(NSSlider *)sender;
- (void)onActionButton:(NSButton *)sender;
@end

@implementation StudioAppDelegate

- (void)setupMenus {
    NSMenu *menubar = [[NSMenu alloc] initWithTitle:@"MainMenu"];
    NSMenuItem *appItem = [[NSMenuItem alloc] initWithTitle:@"ObuntuStudio" action:NULL keyEquivalent:@""];
    NSMenu *appMenu = [[NSMenu alloc] initWithTitle:@"ObuntuStudio"];
    [appMenu addItemWithTitle:@"About ObuntuStudio" action:NULL keyEquivalent:@""];
    [appMenu addItem:[NSMenuItem separatorItem]];
    [appMenu addItemWithTitle:@"Quit ObuntuStudio" action:@selector(terminate:) keyEquivalent:@"q"];
    [appItem setSubmenu:appMenu];
    [menubar addItem:appItem];

    NSMenuItem *viewItem = [[NSMenuItem alloc] initWithTitle:@"View" action:NULL keyEquivalent:@""];
    NSMenu *viewMenu = [[NSMenu alloc] initWithTitle:@"View"];
    [viewMenu addItemWithTitle:@"Refresh Canvas" action:@selector(onActionButton:) keyEquivalent:@"r"];
    [viewItem setSubmenu:viewMenu];
    [menubar addItem:viewItem];

    [[NSApplication sharedApplication] setMainMenu:menubar];
}

- (void)applicationDidFinishLaunching:(NSNotification *)notification {
    (void)notification;
    [self setupMenus];

    NSRect frame = NSMakeRect(0, 0, 720, 480);
    _window = [[NSWindow alloc] initWithContentRect:frame
                                          styleMask:(NSWindowStyleMaskTitled |
                                                     NSWindowStyleMaskClosable |
                                                     NSWindowStyleMaskMiniaturizable |
                                                     NSWindowStyleMaskResizable)
                                            backing:NSBackingStoreBuffered
                                              defer:NO];
    [_window setTitle:@"Obuntu Studio (Apple-Free Universal)"];
    [_window center];

    _canvas = [[StudioCanvasView alloc] initWithFrame:frame];
    [_canvas setAutoresizingMask:(NSViewWidthSizable | NSViewHeightSizable)];
    [_canvas setSliderValue:50.0];
    [_canvas setHttpStatus:@"NSURLSession ready"];

    // Native AppKit control bar along the bottom
    NSButton *pulseBtn = [NSButton buttonWithTitle:@"Pulse" target:self action:@selector(onActionButton:)];
    [pulseBtn setFrame:NSMakeRect(24, 24, 96, 32)];
    [_canvas addSubview:pulseBtn];

    NSButton *check = [NSButton checkboxWithTitle:@"Live DSP" target:self action:@selector(onActionButton:)];
    [check setFrame:NSMakeRect(132, 28, 100, 24)];
    [check setState:NSControlStateValueOn];
    [_canvas addSubview:check];

    NSSlider *slider = [NSSlider sliderWithValue:50.0 minValue:0.0 maxValue:100.0 target:self action:@selector(onSliderChanged:)];
    [slider setFrame:NSMakeRect(240, 28, 160, 24)];
    [_canvas addSubview:slider];

    NSArray *segLabels = [NSArray arrayWithObjects:@"Spectrum", @"Wave", @"Both", nil];
    NSSegmentedControl *seg = [NSSegmentedControl segmentedControlWithLabels:segLabels
                                                                trackingMode:0
                                                                      target:self
                                                                      action:@selector(onActionButton:)];
    [seg setFrame:NSMakeRect(416, 26, 176, 28)];
    [seg setSelectedSegment:2];
    [_canvas addSubview:seg];

    _progress = [[NSProgressIndicator alloc] initWithFrame:NSMakeRect(24, 66, 672, 16)];
    [_progress setIndeterminate:NO];
    [_progress setMinValue:0.0];
    [_progress setMaxValue:100.0];
    [_progress setDoubleValue:42.0];
    [_canvas addSubview:_progress];

    _statusLabel = [NSTextField labelWithString:@"Foundation NSTimer + NSURLSession Active"];
    [_statusLabel setFrame:NSMakeRect(602, 30, 104, 20)];
    [_statusLabel setTextColor:[NSColor whiteColor]];
    [_canvas addSubview:_statusLabel];

    [_window setContentView:_canvas];
    [_window makeKeyAndOrderFront:nil];

    // Exercise Foundation NSTimer
    _timer = [NSTimer scheduledTimerWithTimeInterval:0.08
                                              target:self
                                            selector:@selector(onTimer:)
                                            userInfo:nil
                                             repeats:YES];

    // Exercise Foundation NSURLSession (loopback probe — never stalls offline)
    NSURL *probeUrl = [NSURL URLWithString:@"http://127.0.0.1:1/obuntu-probe"];
    NSURLSession *session = [NSURLSession sharedSession];
    StudioCanvasView *canvasRef = _canvas;
    NSURLSessionDataTask *task = [session dataTaskWithURL:probeUrl
                                        completionHandler:^(NSData *data, NSURLResponse *response, NSError *error) {
        (void)data;
        (void)response;
        NSString *msg = error ? @"probe ok (offline)" : @"HTTP 200";
        dispatch_async(dispatch_get_main_queue(), ^{
            [canvasRef setHttpStatus:msg];
        });
    }];
    [task resume];

    fprintf(stderr, "[ObuntuStudio] launched on %s\n", OBUNTU_ARCH_LABEL);
}

- (void)onTimer:(NSTimer *)timer {
    (void)timer;
    _tick += 1;
    [_canvas setTick:_tick];
    [_progress setDoubleValue:(double)((_tick * 7) % 100)];
}

- (void)onSliderChanged:(NSSlider *)sender {
    [_canvas setSliderValue:[sender doubleValue]];
}

- (void)onActionButton:(NSButton *)sender {
    (void)sender;
    _tick += 5;
    [_canvas setTick:_tick];
}

- (BOOL)applicationShouldTerminateAfterLastWindowClosed:(NSApplication *)sender {
    (void)sender;
    return YES;
}

@end

int main(int argc, const char *argv[]) {
    (void)argc;
    (void)argv;
    NSAutoreleasePool *pool = [[NSAutoreleasePool alloc] init];
    NSApplication *app = [NSApplication sharedApplication];
    [app setActivationPolicy:NSApplicationActivationPolicyRegular];
    StudioAppDelegate *delegate = [[StudioAppDelegate alloc] init];
    [app setDelegate:delegate];
    [app run];
    [pool drain];
    return 0;
}
