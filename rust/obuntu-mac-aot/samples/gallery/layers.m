// A window of layers: colours that run into each other, shadows, masks, shapes, text, and
// things that move by themselves or when they are told to.
#import "appkit.h"

@interface Layers : NSObject { NSWindow *window; NSView *card; CALayer *ball; CAShapeLayer *ring; BOOL there; } @end
@implementation Layers
static CGColorRef tint(CGFloat h, CGFloat s, CGFloat b, CGFloat a) { return [[NSColor colorWithHue:h saturation:s brightness:b alpha:a] CGColor]; }
- (void)animationDidStart:(CAAnimation *)a { NSLog(@"layers: began"); }
- (void)animationDidStop:(CAAnimation *)a finished:(BOOL)f { NSLog(@"layers: ended %d", f); }
- (void)go:(id)s {
    there = !there;
    [ball setFrame:there ? NSMakeRect(540, 30, 40, 40) : NSMakeRect(30, 30, 40, 40)]; // by itself
    [NSAnimationContext runAnimationGroup:^(NSAnimationContext *c) {
        [c setDuration:0.6]; [[card animator] setFrame:there ? NSMakeRect(420, 250, 170, 110) : NSMakeRect(420, 300, 120, 80)]; [[card animator] setAlphaValue:there ? 0.5 : 1];
    } completionHandler:^{ NSLog(@"layers: card is there"); }];
    CABasicAnimation *draw = [CABasicAnimation animationWithKeyPath:@"strokeEnd"];
    [draw setFromValue:[NSNumber numberWithDouble:0]]; [draw setToValue:[NSNumber numberWithDouble:1]]; [draw setDuration:0.8]; [draw setDelegate:self]; [ring addAnimation:draw forKey:@"draw"];
}
- (void)start {
    window = [[NSWindow alloc] initWithContentRect:NSMakeRect(0, 0, 620, 452) styleMask:15 backing:2 defer:NO]; [window setTitle:@"Layers"];
    NSView *content = [[NSView alloc] initWithFrame:NSMakeRect(0, 0, 620, 452)]; [content setWantsLayer:YES];
    CALayer *root = [content layer];
    CAGradientLayer *sky = [CAGradientLayer layer];
    [sky setFrame:NSMakeRect(20, 260, 170, 130)]; [sky setCornerRadius:14]; [sky setColors:[NSArray arrayWithObjects:(id)tint(0.6, 0.8, 0.9, 1), (id)tint(0.85, 0.7, 0.9, 1), (id)tint(0.08, 0.8, 1, 1), nil]];
    [sky setStartPoint:(NSPoint){0, 0}]; [sky setEndPoint:(NSPoint){1, 1}]; [root addSublayer:sky];
    CATextLayer *words = [CATextLayer layer]; [words setString:@"Up is up"]; [words setFontSize:20]; [words setForegroundColor:tint(0, 0, 1, 1)]; [words setFrame:NSMakeRect(0, 90, 170, 30)]; [words setAlignmentMode:@"center"]; [sky addSublayer:words];
    CALayer *raised = [CALayer layer]; [raised setFrame:NSMakeRect(220, 280, 160, 100)]; [raised setCornerRadius:10]; [raised setBackgroundColor:tint(0, 0, 0.95, 1)]; [raised setShadowOpacity:0.8]; [raised setShadowRadius:10]; [raised setShadowOffset:(NSSize){0, -8}]; [root addSublayer:raised];
    CALayer *cut = [CALayer layer]; [cut setFrame:NSMakeRect(20, 130, 110, 110)]; [cut setBackgroundColor:tint(0.35, 0.7, 0.8, 1)];
    CAShapeLayer *hole = [CAShapeLayer layer]; [hole setPath:CGPathCreateWithEllipseInRect(NSMakeRect(5, 5, 100, 100), 0)]; [hole setFrame:NSMakeRect(0, 0, 110, 110)]; [cut setMask:hole]; [root addSublayer:cut];
    CALayer *corner = [CALayer layer]; [corner setFrame:NSMakeRect(0, 0, 55, 55)]; [corner setBackgroundColor:tint(0.15, 0.8, 0.9, 1)]; [cut addSublayer:corner];
    ring = [CAShapeLayer layer]; [ring setPath:CGPathCreateWithEllipseInRect(NSMakeRect(10, 10, 80, 80), 0)]; [ring setFrame:NSMakeRect(160, 135, 100, 100)]; [ring setFillColor:0]; [ring setStrokeColor:tint(0.55, 0.8, 1, 1)]; [ring setLineWidth:8]; [ring setLineCap:@"round"]; [root addSublayer:ring];
    CALayer *turned = [CALayer layer]; [turned setFrame:NSMakeRect(300, 150, 70, 70)]; [turned setBackgroundColor:tint(0.95, 0.7, 0.9, 1)]; [turned setBorderWidth:4]; [turned setBorderColor:tint(0, 0, 1, 1)]; [turned setTransform:CATransform3DMakeRotation(0.35, 0, 0, 1)]; [root addSublayer:turned];
    CAReplicatorLayer *many = [CAReplicatorLayer layer]; [many setFrame:NSMakeRect(420, 130, 110, 110)]; [many setInstanceCount:10]; [many setInstanceTransform:CATransform3DMakeRotation(-0.6283185, 0, 0, 1)]; [many setInstanceAlphaOffset:-0.09];
    CALayer *spoke = [CALayer layer]; [spoke setFrame:NSMakeRect(50, 80, 10, 26)]; [spoke setCornerRadius:5]; [spoke setBackgroundColor:tint(0, 0, 0.9, 1)]; [many addSublayer:spoke]; [root addSublayer:many];
    ball = [CALayer layer]; [ball setFrame:NSMakeRect(30, 30, 40, 40)]; [ball setCornerRadius:20]; [ball setBackgroundColor:tint(0.04, 0.85, 1, 1)]; [root addSublayer:ball];
    card = [[NSView alloc] initWithFrame:NSMakeRect(420, 300, 120, 80)]; [card setWantsLayer:YES]; [[card layer] setCornerRadius:16]; [[card layer] setMasksToBounds:YES]; [[card layer] setBackgroundColor:tint(0.72, 0.6, 0.7, 1)];
    NSTextField *t = [NSTextField labelWithString:@"A view"]; [t setFrame:NSMakeRect(12, 40, 90, 18)]; [card addSubview:t]; [content addSubview:card];
    NSButton *go = [NSButton buttonWithTitle:@"Go" target:self action:@selector(go:)]; [go setFrame:NSMakeRect(20, 410, 70, 26)]; [content addSubview:go];
    [window setContentView:content]; [window center]; [window makeKeyAndOrderFront:0];
}
@end
void show_layers(void) { [[Layers new] start]; }
