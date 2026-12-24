// A window with a collection view: a row of cards that scrolls across, and a grid under it
// whose title stays in sight.
#import "appkit.h"

@interface Face : NSView { @public CGFloat hue; BOOL on; NSTextField *name; } @end
@implementation Face
- (BOOL)isFlipped { return YES; }
- (NSView *)hitTest:(NSPoint)p { return [super hitTest:p] ? self : 0; }
- (void)drawRect:(NSRect)r {
    NSRect b = [self bounds]; b.origin.x += 3; b.origin.y += 3; b.size.width -= 6; b.size.height -= 6;
    NSBezierPath *p = [NSBezierPath bezierPathWithRoundedRect:b xRadius:9 yRadius:9];
    [[NSColor colorWithHue:hue saturation:0.55 brightness:0.62 alpha:1] set]; [p fill];
    if (on) { [[NSColor controlAccentColor] set]; [p setLineWidth:4]; [p stroke]; }
}
@end
@interface Card : NSCollectionViewItem @end
@implementation Card
- (void)loadView {
    Face *f = [[Face alloc] initWithFrame:NSMakeRect(0, 0, 100, 60)];
    f->name = [NSTextField labelWithString:@""]; [f->name setFrame:NSMakeRect(14, 12, 80, 18)]; [f addSubview:f->name];
    [self setView:f];
}
- (void)setSelected:(BOOL)b { [super setSelected:b]; ((Face *)[self view])->on = b; [[self view] setNeedsDisplay:YES]; }
@end
@interface Head : NSView { @public NSTextField *name; } @end
@implementation Head
- (instancetype)initWithFrame:(NSRect)r { if ((self = [super initWithFrame:r])) { name = [NSTextField labelWithString:@""]; [name setFont:[NSFont boldSystemFontOfSize:13]]; [name setFrame:NSMakeRect(12, 5, 300, 18)]; [self addSubview:name]; } return self; }
- (void)drawRect:(NSRect)r { [[NSColor windowBackgroundColor] set]; [NSBezierPath fillRect:[self bounds]]; }
@end

@interface Grid : NSObject { NSWindow *window; NSCollectionView *view; NSMutableArray *names; NSInteger made; NSPopover *about; NSTextField *name; } @end
@implementation Grid
- (NSInteger)numberOfSectionsInCollectionView:(NSCollectionView *)v { return 2; }
- (NSInteger)collectionView:(NSCollectionView *)v numberOfItemsInSection:(NSInteger)s { return s ? [names count] : 12; }
- (NSCollectionViewItem *)collectionView:(NSCollectionView *)v itemForRepresentedObjectAtIndexPath:(NSIndexPath *)p {
    Card *c = [v makeItemWithIdentifier:@"card" forIndexPath:p]; Face *f = (Face *)[c view];
    [f->name setStringValue:[p section] ? [names objectAtIndex:[p item]] : [NSString stringWithFormat:@"Card %ld", [p item] + 1]];
    f->hue = ([p item] * 37 % 100) / 100.0; [f setNeedsDisplay:YES]; [f->name setAlphaValue:[p section] && [p item] == 1 ? 0.35 : 1];
    return c;
}
- (NSView *)collectionView:(NSCollectionView *)v viewForSupplementaryElementOfKind:(NSString *)k atIndexPath:(NSIndexPath *)p {
    Head *h = [v makeSupplementaryViewOfKind:k withIdentifier:@"head" forIndexPath:p]; [h->name setStringValue:[p section] ? @"All of them" : @"Lately"]; return h;
}
- (void)collectionView:(NSCollectionView *)v didSelectItemsAtIndexPaths:(NSSet *)p { NSIndexPath *i = [p anyObject]; NSLog(@"grid: chose %ld of section %ld, %ld in all", [i item] + 1, [i section], [[v selectionIndexPaths] count]); }
- (id)collectionView:(NSCollectionView *)v pasteboardWriterForItemAtIndexPath:(NSIndexPath *)p {
    if (![p section]) return 0;
    NSPasteboardItem *w = [NSPasteboardItem new]; [w setString:[NSString stringWithFormat:@"%ld", [p item]] forType:@"org.obuntu.gallery.card"]; return w;
}
- (NSUInteger)collectionView:(NSCollectionView *)v validateDrop:(id<NSDraggingInfo>)i proposedIndexPath:(NSIndexPath **)p dropOperation:(NSInteger *)o { *o = 1; return [*p section] ? 16 : 0; }
- (BOOL)collectionView:(NSCollectionView *)v acceptDrop:(id<NSDraggingInfo>)i indexPath:(NSIndexPath *)p dropOperation:(NSInteger)o {
    NSInteger from = [(id)[[i draggingPasteboard] stringForType:@"org.obuntu.gallery.card"] integerValue], to = [p item];
    NSString *n = [[names objectAtIndex:from] retain]; [names removeObjectAtIndex:from]; if (from < to) to--; [names insertObject:n atIndex:to];
    [v reloadData]; NSLog(@"grid: %@ is at %ld", n, to + 1); return YES;
}
- (void)add:(id)s { [names insertObject:[NSString stringWithFormat:@"New %ld", ++made] atIndex:0]; [view insertItemsAtIndexPaths:[NSSet setWithObject:[NSIndexPath indexPathForItem:0 inSection:1]]]; }
- (void)drop:(id)s {
    NSSet *gone = [view selectionIndexPaths];
    [view performBatchUpdates:^{
        for (NSInteger i = [names count] - 1; i >= 0; i--) for (NSUInteger k = 0; k < [gone count]; k++) { NSIndexPath *p = [[gone allObjects] objectAtIndex:k]; if ([p section] == 1 && [p item] == i) [names removeObjectAtIndex:i]; }
        [view deleteItemsAtIndexPaths:gone];
    } completionHandler:^(BOOL done) { NSLog(@"grid: %ld left", [names count]); }];
}
- (void)popoverDidClose:(NSNotification *)n { NSLog(@"grid: the popover closed"); }
- (void)done:(id)s { NSLog(@"grid: named %@", [name stringValue]); [about performClose:s]; }
- (void)about:(NSView *)s {
    if (!about) {
        NSView *v = [[NSView alloc] initWithFrame:NSMakeRect(0, 0, 220, 104)];
        NSTextField *l = [NSTextField labelWithString:@"What is it called?"]; [l setFrame:NSMakeRect(16, 72, 190, 18)]; [v addSubview:l];
        name = [NSTextField textFieldWithString:@""]; [name setFrame:NSMakeRect(16, 44, 188, 22)]; [v addSubview:name];
        NSButton *b = [NSButton buttonWithTitle:@"Done" target:self action:@selector(done:)]; [b setFrame:NSMakeRect(134, 8, 70, 26)]; [v addSubview:b];
        NSViewController *c = [NSViewController new]; [c setView:v];
        about = [NSPopover new]; [about setContentViewController:c]; [about setBehavior:1]; [about setDelegate:self];
    }
    [about showRelativeToRect:NSMakeRect(0, 0, 0, 0) ofView:s preferredEdge:3];
}
static NSCollectionLayoutSize *sized(NSCollectionLayoutDimension *w, NSCollectionLayoutDimension *h) { return [NSCollectionLayoutSize sizeWithWidthDimension:w heightDimension:h]; }
- (void)start {
    names = [[NSMutableArray array] retain];
    for (int i = 0; i < 60; i++) [names addObject:[NSString stringWithFormat:@"Item %d", i + 1]];
    window = [[NSWindow alloc] initWithContentRect:NSMakeRect(0, 0, 620, 452) styleMask:15 backing:2 defer:NO];
    [window setTitle:@"Grid"];
    NSView *content = [[NSView alloc] initWithFrame:NSMakeRect(0, 0, 620, 452)];
    NSButton *add = [NSButton buttonWithTitle:@"Add" target:self action:@selector(add:)], *drop = [NSButton buttonWithTitle:@"Remove" target:self action:@selector(drop:)];
    NSButton *ask = [NSButton buttonWithTitle:@"Name…" target:self action:@selector(about:)]; [ask setFrame:NSMakeRect(188, 416, 80, 26)]; [ask setAutoresizingMask:8];
    [add setFrame:NSMakeRect(12, 416, 70, 26)]; [drop setFrame:NSMakeRect(90, 416, 90, 26)]; [add setAutoresizingMask:8]; [drop setAutoresizingMask:8];
    view = [[NSCollectionView alloc] initWithFrame:NSMakeRect(0, 0, 620, 405)];
    [view setCollectionViewLayout:[[NSCollectionViewCompositionalLayout alloc] initWithSectionProvider:^NSCollectionLayoutSection *(NSInteger s, id environment) {
        Class d = [NSCollectionLayoutDimension class];
        NSCollectionLayoutItem *item = [NSCollectionLayoutItem itemWithLayoutSize:sized([d fractionalWidthDimension:s ? 0.25 : 1], [d fractionalHeightDimension:1])];
        [item setContentInsets:(NSDirectionalEdgeInsets){3, 3, 3, 3}];
        NSCollectionLayoutGroup *group = [NSCollectionLayoutGroup horizontalGroupWithLayoutSize:sized(s ? [d fractionalWidthDimension:1] : [d absoluteDimension:170], [d absoluteDimension:s ? 70 : 96]) subitems:[NSArray arrayWithObjects:item, nil]];
        NSCollectionLayoutSection *section = [NSCollectionLayoutSection sectionWithGroup:group];
        [section setContentInsets:(NSDirectionalEdgeInsets){4, 10, 8, 10}];
        if (!s) [section setOrthogonalScrollingBehavior:1];
        NSCollectionLayoutBoundarySupplementaryItem *head = [NSCollectionLayoutBoundarySupplementaryItem boundarySupplementaryItemWithLayoutSize:sized([d fractionalWidthDimension:1], [d absoluteDimension:28]) elementKind:@"UICollectionElementKindSectionHeader" alignment:1];
        [head setPinToVisibleBounds:YES]; [section setBoundarySupplementaryItems:[NSArray arrayWithObjects:head, nil]];
        return section;
    }]];
    [view registerClass:[Card class] forItemWithIdentifier:@"card"]; [view registerClass:[Head class] forSupplementaryViewOfKind:@"UICollectionElementKindSectionHeader" withIdentifier:@"head"];
    [view registerForDraggedTypes:[NSArray arrayWithObjects:@"org.obuntu.gallery.card", nil]]; [view setSelectable:YES]; [view setAllowsMultipleSelection:YES]; [view setDataSource:self]; [view setDelegate:self];
    NSScrollView *scroll = [[NSScrollView alloc] initWithFrame:NSMakeRect(0, 0, 620, 405)];
    [scroll setHasVerticalScroller:YES]; [scroll setDocumentView:view]; [scroll setAutoresizingMask:18];
    [content addSubview:scroll]; [content addSubview:add]; [content addSubview:drop]; [content addSubview:ask];
    [window setContentView:content]; [window center]; [window makeKeyAndOrderFront:0];
}
@end
void show_grid(void) { [[Grid new] start]; }
