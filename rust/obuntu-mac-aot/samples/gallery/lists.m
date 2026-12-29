// A window with a table of the app's own views, and an outline.
#import "appkit.h"

@interface Lists : NSObject { NSWindow *window; NSArray *top, *fruit, *tools; NSTableView *table; NSTextField *said; } @end
@implementation Lists
- (NSInteger)numberOfRowsInTableView:(NSTableView *)t { return 500; }
- (NSView *)tableView:(NSTableView *)t viewForTableColumn:(NSTableColumn *)c row:(NSInteger)r {
    if ([[c identifier] isEqualToString:@"on"]) {
        NSButton *b = [t makeViewWithIdentifier:@"on" owner:self];
        if (!b) { b = [NSButton checkboxWithTitle:@"" target:0 action:0]; [b setIdentifier:@"on"]; }
        [b setState:r % 3 == 0];
        return b;
    }
    NSTextField *l = [t makeViewWithIdentifier:[c identifier] owner:self];
    if (!l) { l = [NSTextField labelWithString:@""]; [l setIdentifier:[c identifier]]; }
    NSInteger n = [[[t sortDescriptors] firstObject] ascending] || ![[t sortDescriptors] count] ? r : 499 - r;
    [l setStringValue:[[c identifier] isEqualToString:@"name"] ? [NSString stringWithFormat:@"Document %ld", n + 1] : [NSString stringWithFormat:@"%ld KB", (n * 37) % 900 + 12]];
    return l;
}
- (void)tableView:(NSTableView *)t sortDescriptorsDidChange:(NSArray *)old { [t reloadData]; }
- (void)tableViewSelectionDidChange:(NSNotification *)n { [said setStringValue:[NSString stringWithFormat:@"Row %ld", [table selectedRow] + 1]]; NSLog(@"lists: row %ld", [table selectedRow] + 1); }
- (NSArray *)under:(id)i { return !i ? top : i == [top objectAtIndex:0] ? fruit : i == [top objectAtIndex:1] ? tools : 0; }
- (NSInteger)outlineView:(NSOutlineView *)o numberOfChildrenOfItem:(id)i { return [[self under:i] count]; }
- (id)outlineView:(NSOutlineView *)o child:(NSInteger)n ofItem:(id)i { return [[self under:i] objectAtIndex:n]; }
- (BOOL)outlineView:(NSOutlineView *)o isItemExpandable:(id)i { return [self under:i] != 0; }
- (id)outlineView:(NSOutlineView *)o objectValueForTableColumn:(NSTableColumn *)c byItem:(id)i { return i; }
- (NSArray *)toolbarDefaultItemIdentifiers:(NSToolbar *)t { return [NSArray arrayWithObjects:@"NSToolbarToggleSidebarItem", @"NSToolbarFlexibleSpaceItem", @"add", @"more", @"search", nil]; }
- (NSToolbarItem *)toolbar:(NSToolbar *)t itemForItemIdentifier:(NSString *)i willBeInsertedIntoToolbar:(BOOL)b {
    if ([i isEqualToString:@"search"]) return [[NSSearchToolbarItem alloc] initWithItemIdentifier:i];
    if ([i isEqualToString:@"more"]) {
        NSMenuToolbarItem *m = [[NSMenuToolbarItem alloc] initWithItemIdentifier:i];
        NSMenu *menu = [[NSMenu alloc] initWithTitle:@""]; [menu addItemWithTitle:@"Duplicate" action:@selector(add:) keyEquivalent:@""]; [menu addItemWithTitle:@"Export" action:@selector(add:) keyEquivalent:@""];
        [m setTitle:@"More"]; [m setBordered:YES]; [m setMenu:menu];
        return m;
    }
    if (![i isEqualToString:@"add"]) return 0;
    NSToolbarItem *a = [[NSToolbarItem alloc] initWithItemIdentifier:i];
    [a setTitle:@"Add"]; [a setBordered:YES]; [a setTarget:self]; [a setAction:@selector(add:)];
    return a;
}
- (void)add:(id)s { [said setStringValue:@"Added"]; NSLog(@"lists: added"); }
- (void)start {
    top = [[NSArray arrayWithObjects:@"Fruit", @"Tools", @"Empty", nil] retain];
    fruit = [[NSArray arrayWithObjects:@"Apple", @"Banana", @"Cherry", nil] retain];
    tools = [[NSArray arrayWithObjects:@"Hammer", @"Saw", nil] retain];
    window = [[NSWindow alloc] initWithContentRect:NSMakeRect(0, 0, 620, 400) styleMask:15 backing:2 defer:NO];
    [window setTitle:@"Lists"];
    NSView *content = [[NSView alloc] initWithFrame:NSMakeRect(0, 0, 430, 400)];
    said = [NSTextField labelWithString:@"Nothing chosen"]; [said setFrame:NSMakeRect(10, 372, 300, 20)]; [said setAutoresizingMask:8];
    [content addSubview:said];
    NSOutlineView *outline = [[NSOutlineView alloc] initWithFrame:NSMakeRect(0, 0, 180, 400)];
    NSTableColumn *one = [[NSTableColumn alloc] initWithIdentifier:@"item"];
    [outline addTableColumn:one]; [outline setOutlineTableColumn:one]; [outline setRowHeight:24]; [outline setStyle:3];
    [outline setDataSource:self]; [outline setDelegate:self];
    NSScrollView *left = [[NSScrollView alloc] initWithFrame:NSMakeRect(0, 0, 180, 400)];
    [left setHasVerticalScroller:YES]; [left setDocumentView:outline]; [left setAutoresizingMask:16];
    [outline expandItem:[top objectAtIndex:0]];
    table = [[NSTableView alloc] initWithFrame:NSMakeRect(0, 0, 430, 360)];
    for (int i = 0; i < 3; i++) {
        NSTableColumn *c = [[NSTableColumn alloc] initWithIdentifier:(NSString *[]){@"on", @"name", @"size"}[i]];
        [c setTitle:(NSString *[]){@"", @"Name", @"Size"}[i]]; [c setWidth:(CGFloat[]){24, 260, 100}[i]];
        if (i == 1) [c setSortDescriptorPrototype:[NSSortDescriptor sortDescriptorWithKey:@"name" ascending:YES]];
        [table addTableColumn:c];
    }
    [table setHeaderView:[[NSTableHeaderView alloc] initWithFrame:NSMakeRect(0, 0, 430, 24)]];
    [table setRowHeight:22]; [table setAllowsMultipleSelection:YES]; [table setUsesAlternatingRowBackgroundColors:YES];
    [table setDataSource:self]; [table setDelegate:self];
    NSScrollView *right = [[NSScrollView alloc] initWithFrame:NSMakeRect(0, 0, 430, 365)];
    [right setHasVerticalScroller:YES]; [right setBorderType:1]; [right setDocumentView:table]; [right setAutoresizingMask:18];
    [content addSubview:right];
    NSViewController *side = [NSViewController new], *main = [NSViewController new];
    [side setView:left]; [main setView:content];
    NSSplitViewController *split = [NSSplitViewController new];
    [split addSplitViewItem:[NSSplitViewItem sidebarWithViewController:side]];
    [split addSplitViewItem:[NSSplitViewItem splitViewItemWithViewController:main]];
    [window setContentViewController:split];
    NSToolbar *bar = [[NSToolbar alloc] initWithIdentifier:@"bar"]; [bar setDelegate:self]; [window setToolbar:bar];
    [window center]; [window makeKeyAndOrderFront:0];
}
@end
void show_lists(void) { [[Lists new] start]; }
