// A window to drag things in: rows that are put in another order, a swatch the app drags by
// itself, a box that takes swatches, words and files, and a text view that takes words.
#import "appkit.h"
#define WORDS @"public.utf8-plain-text"
#define ROW @"org.obuntu.gallery.row"
#define HUE @"org.obuntu.gallery.hue"

static void swatch(NSRect b, CGFloat hue) { [[NSColor colorWithHue:hue saturation:0.6 brightness:0.8 alpha:1] set]; [[NSBezierPath bezierPathWithRoundedRect:b xRadius:8 yRadius:8] fill]; }

@interface Swatch : NSView { @public CGFloat hue; } @end
@implementation Swatch
- (void)drawRect:(NSRect)r { swatch([self bounds], hue); }
- (void)mouseDown:(NSEvent *)e {}
- (void)mouseDragged:(NSEvent *)e {
    NSPasteboardItem *w = [NSPasteboardItem new]; CGFloat h = hue; NSRect b = [self bounds];
    [w setString:[NSString stringWithFormat:@"%f", hue] forType:HUE]; [w setString:[NSString stringWithFormat:@"Hue %.2f", hue] forType:WORDS];
    NSDraggingItem *i = [[NSDraggingItem alloc] initWithPasteboardWriter:w];
    [i setDraggingFrame:b contents:[NSImage imageWithSize:b.size flipped:NO drawingHandler:^BOOL(NSRect r) { swatch(r, h); return YES; }]];
    [self beginDraggingSessionWithItems:[NSArray arrayWithObjects:i, nil] event:e source:self];
}
- (NSUInteger)draggingSession:(id)s sourceOperationMaskForDraggingContext:(NSInteger)c { return 1; }
- (void)draggingSession:(id)s endedAtPoint:(NSPoint)p operation:(NSUInteger)o { NSLog(@"drag: the swatch ended with %lu", o); }
@end

@interface Box : NSView { @public CGFloat hue; BOOL over; NSTextField *said; } @end
@implementation Box
- (void)drawRect:(NSRect)r {
    NSRect b = [self bounds]; b.origin.x += 2; b.origin.y += 2; b.size.width -= 4; b.size.height -= 4;
    if (hue >= 0) swatch(b, hue);
    NSBezierPath *p = [NSBezierPath bezierPathWithRoundedRect:b xRadius:8 yRadius:8]; [p setLineWidth:over ? 4 : 1];
    [over ? [NSColor controlAccentColor] : [NSColor labelColor] set]; [p stroke];
}
- (void)light:(BOOL)b { over = b; [self setNeedsDisplay:YES]; }
- (NSUInteger)draggingEntered:(id<NSDraggingInfo>)i { [self light:YES]; return [i draggingSourceOperationMask] & 1; }
- (void)draggingExited:(id<NSDraggingInfo>)i { [self light:NO]; }
- (BOOL)performDragOperation:(id<NSDraggingInfo>)i {
    [self light:NO];
    NSPasteboard *b = [i draggingPasteboard]; NSString *h = [b stringForType:HUE];
    NSArray *files = [b readObjectsForClasses:[NSArray arrayWithObjects:[NSURL class], nil] options:0];
    if (h) hue = [(id)h doubleValue];
    NSString *what = [files count] ? [NSString stringWithFormat:@"%ld files, %@", [files count], [[files firstObject] lastPathComponent]] : [b stringForType:WORDS];
    [said setStringValue:what ? what : @"?"]; NSLog(@"drag: the box took %@", what);
    return what != 0;
}
@end

@interface Dragging : NSObject { NSWindow *window; NSMutableArray *names; NSTableView *table; } @end
@implementation Dragging
- (NSInteger)numberOfRowsInTableView:(NSTableView *)t { return [names count]; }
- (NSView *)tableView:(NSTableView *)t viewForTableColumn:(NSTableColumn *)c row:(NSInteger)r {
    NSTextField *l = [t makeViewWithIdentifier:@"name" owner:self];
    if (!l) { l = [NSTextField labelWithString:@""]; [l setIdentifier:@"name"]; }
    [l setStringValue:[names objectAtIndex:r]]; return l;
}
- (id)tableView:(NSTableView *)t pasteboardWriterForRow:(NSInteger)r {
    NSPasteboardItem *w = [NSPasteboardItem new]; [w setString:[NSString stringWithFormat:@"%ld", r] forType:ROW]; [w setString:[names objectAtIndex:r] forType:WORDS]; return w;
}
- (NSUInteger)tableView:(NSTableView *)t validateDrop:(id<NSDraggingInfo>)i proposedRow:(NSInteger)r proposedDropOperation:(NSUInteger)o {
    if (o == 0) [t setDropRow:r dropOperation:1];
    return [i draggingSource] == t ? 16 : 1;
}
- (BOOL)tableView:(NSTableView *)t acceptDrop:(id<NSDraggingInfo>)i row:(NSInteger)r dropOperation:(NSUInteger)o {
    NSString *from = [i draggingSource] == t ? [[i draggingPasteboard] stringForType:ROW] : 0, *what = [[i draggingPasteboard] stringForType:WORDS];
    if (!what) return NO;
    [what retain];
    if (from) { NSInteger f = [(id)from integerValue]; [names removeObjectAtIndex:f]; if (f < r) r--; }
    [names insertObject:what atIndex:r]; [t reloadData]; NSLog(@"drag: %@ is at %ld of %ld", what, r + 1, [names count]);
    return YES;
}
- (void)start {
    names = [[NSMutableArray array] retain];
    for (int i = 0; i < 8; i++) [names addObject:(NSString *[]){@"Amber", @"Birch", @"Cedar", @"Dune", @"Ember", @"Fern", @"Grove", @"Heath"}[i]];
    window = [[NSWindow alloc] initWithContentRect:NSMakeRect(0, 0, 560, 320) styleMask:15 backing:2 defer:NO]; [window setTitle:@"Drag"];
    NSView *all = [[NSView alloc] initWithFrame:NSMakeRect(0, 0, 560, 320)];
    table = [[NSTableView alloc] initWithFrame:NSMakeRect(0, 0, 220, 300)];
    NSTableColumn *c = [[NSTableColumn alloc] initWithIdentifier:@"name"]; [c setWidth:200]; [table addTableColumn:c]; [table setHeaderView:0]; [table setRowHeight:26];
    [table setDataSource:self]; [table setDelegate:self]; [table registerForDraggedTypes:[NSArray arrayWithObjects:ROW, WORDS, nil]]; [table setDraggingSourceOperationMask:1 forLocal:NO];
    NSScrollView *left = [[NSScrollView alloc] initWithFrame:NSMakeRect(10, 10, 220, 300)]; [left setBorderType:1]; [left setHasVerticalScroller:YES]; [left setDocumentView:table]; [all addSubview:left];
    for (int i = 0; i < 4; i++) { Swatch *s = [[Swatch alloc] initWithFrame:NSMakeRect(250 + i * 76, 254, 60, 50)]; s->hue = i * 0.23 + 0.05; [all addSubview:s]; }
    Box *box = [[Box alloc] initWithFrame:NSMakeRect(250, 140, 290, 96)]; box->hue = -1; box->said = [NSTextField labelWithString:@"Drop something here"]; [box->said setFrame:NSMakeRect(14, 38, 262, 20)]; [box addSubview:box->said];
    [box registerForDraggedTypes:[NSArray arrayWithObjects:HUE, WORDS, @"public.file-url", nil]]; [all addSubview:box];
    NSScrollView *text = [NSTextView scrollableTextView]; [text setFrame:NSMakeRect(250, 10, 290, 112)]; [text setBorderType:1]; [(NSTextView *)[text documentView] setString:@"Words go in here."]; [all addSubview:text];
    [window setContentView:all]; [window center]; [window makeKeyAndOrderFront:0];
}
@end
void show_dragging(void) { [[Dragging new] start]; }
