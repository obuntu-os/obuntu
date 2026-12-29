// A window of text laid out by Core Text: styles on one line, a column of lines, a line cut
// short, and each run marked.
#import "appkit.h"

typedef const struct CTLine *CTLineRef; typedef const struct CTFrame *CTFrameRef; typedef const struct CTSetter *CTFramesetterRef; typedef const struct CTRun *CTRunRef;
typedef struct { long location, length; } CFRange;
typedef struct { uint32_t spec; size_t size; const void *value; } CTParagraphStyleSetting;
extern CTLineRef CTLineCreateWithAttributedString(id s); extern void CTLineDraw(CTLineRef l, void *c); extern double CTLineGetTypographicBounds(CTLineRef l, CGFloat *a, CGFloat *d, CGFloat *g);
extern CTLineRef CTLineCreateTruncatedLine(CTLineRef l, double w, uint32_t how, CTLineRef token); extern NSArray *CTLineGetGlyphRuns(CTLineRef l);
extern double CTRunGetTypographicBounds(CTRunRef r, CFRange range, CGFloat *a, CGFloat *d, CGFloat *g); extern const NSPoint *CTRunGetPositionsPtr(CTRunRef r);
extern CTFramesetterRef CTFramesetterCreateWithAttributedString(id s); extern CTFrameRef CTFramesetterCreateFrame(CTFramesetterRef f, CFRange r, CGPathRef p, id a); extern void CTFrameDraw(CTFrameRef f, void *c); extern NSArray *CTFrameGetLines(CTFrameRef f);
extern id CTParagraphStyleCreate(const CTParagraphStyleSetting *s, size_t n); extern CGPathRef CGPathCreateWithRect(NSRect r, const void *m);
extern void CGContextSetTextPosition(void *c, CGFloat x, CGFloat y); extern void CFRelease(const void *o);
extern NSString *const kCTFontAttributeName, *const kCTForegroundColorAttributeName, *const kCTParagraphStyleAttributeName, *const kCTUnderlineStyleAttributeName;

@interface Page : NSView @end
@implementation Page
static void style(NSMutableAttributedString *s, NSUInteger from, NSUInteger n, NSFont *f, CGFloat hue) {
    [s addAttribute:kCTFontAttributeName value:f range:(NSRange){from, n}];
    [s addAttribute:kCTForegroundColorAttributeName value:(id)[[NSColor colorWithHue:hue saturation:hue < 0 ? 0 : 0.6 brightness:1 alpha:1] CGColor] range:(NSRange){from, n}];
}
- (void)drawRect:(NSRect)r {
    void *c = [[NSGraphicsContext currentContext] CGContext];
    NSMutableAttributedString *s = [[NSMutableAttributedString alloc] initWithString:@"Small, Large and coloured, 日本 too"];
    style(s, 0, 7, [NSFont systemFontOfSize:14], -1); style(s, 7, 5, [NSFont boldSystemFontOfSize:34], 0.1); style(s, 12, 21, [NSFont systemFontOfSize:20], 0.5);
    [s addAttribute:kCTUnderlineStyleAttributeName value:[NSNumber numberWithInteger:1] range:(NSRange){17, 8}];
    CTLineRef line = CTLineCreateWithAttributedString(s);
    CGContextSetTextPosition(c, 20, 400); CTLineDraw(line, c);
    NSArray *runs = CTLineGetGlyphRuns(line);
    for (NSUInteger i = 0; i < [runs count]; i++) {
        CTRunRef run = (CTRunRef)[runs objectAtIndex:i]; CGFloat w = CTRunGetTypographicBounds(run, (CFRange){0, 0}, 0, 0, 0);
        [[NSColor colorWithHue:i * 0.21 saturation:0.7 brightness:0.9 alpha:1] set]; [NSBezierPath fillRect:NSMakeRect(21 + CTRunGetPositionsPtr(run)[0].x, 384, w - 2, 3)];
    }
    CTLineRef cut = CTLineCreateTruncatedLine(line, 220, 1, CTLineCreateWithAttributedString([[NSMutableAttributedString alloc] initWithString:@"…"]));
    CGContextSetTextPosition(c, 20, 340); CTLineDraw(cut, c);
    uint8_t justified = 3; CGFloat indent = 24, after = 8;
    CTParagraphStyleSetting how[] = {{0, 1, &justified}, {1, 8, &indent}, {11, 8, &after}};
    NSMutableAttributedString *p = [[NSMutableAttributedString alloc] initWithString:@"A framesetter breaks a paragraph into lines that fit a box, and spreads the words of each so that both edges are straight.\nThe next paragraph begins further in, and a little lower down than the last."];
    style(p, 0, 199 < [p length] ? 199 : [p length], [NSFont systemFontOfSize:15], -1); [p addAttribute:kCTParagraphStyleAttributeName value:CTParagraphStyleCreate(how, 3) range:(NSRange){0, [p length]}];
    [[NSColor colorWithHue:0 saturation:0 brightness:0.3 alpha:1] set]; [NSBezierPath fillRect:NSMakeRect(20, 60, 260, 240)];
    CTFrameRef f = CTFramesetterCreateFrame(CTFramesetterCreateWithAttributedString(p), (CFRange){0, 0}, CGPathCreateWithRect(NSMakeRect(20, 60, 260, 240), 0), 0);
    CTFrameDraw(f, c);
    static BOOL told; if (!told) { told = YES; NSLog(@"words: %ld runs, %ld lines", [runs count], [CTFrameGetLines(f) count]); }
    CFRelease(line); CFRelease(cut); CFRelease(f);
}
@end
void show_words(void) {
    NSWindow *w = [[NSWindow alloc] initWithContentRect:NSMakeRect(0, 0, 620, 452) styleMask:15 backing:2 defer:NO]; [w setTitle:@"Words"];
    [w setContentView:[[Page alloc] initWithFrame:NSMakeRect(0, 0, 620, 452)]]; [w center]; [w makeKeyAndOrderFront:0];
}
