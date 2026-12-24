// A window with every control the engine draws, to look at and click on.
#import "appkit.h"

char other; // the first letter of an argument: another window
@interface Rows : NSView @end
@implementation Rows
- (BOOL)isFlipped { return YES; }
- (void)drawRect:(NSRect)r {
    for (int i = 0; i < 40; i++) {
        [[NSColor colorWithHue:i / 40.0 saturation:0.5 brightness:0.55 alpha:1] set];
        [NSBezierPath fillRect:NSMakeRect(6, 6 + i * 26, 388, 22)];
        id looks = [NSMutableDictionary dictionary];
        [looks setObject:i % 2 ? [NSFont boldSystemFontOfSize:13] : [NSFont systemFontOfSize:13] forKey:NSFontAttributeName];
        [looks setObject:[NSColor colorWithHue:0 saturation:0 brightness:1 alpha:1] forKey:NSForegroundColorAttributeName];
        [[NSString stringWithFormat:i % 5 ? @"Row %d" : @"Row %d  日本語 👍🏽 ⌘", i + 1] drawAtPoint:NSMakeRect(14, 9 + i * 26, 0, 0).origin withAttributes:looks];
    }
}
@end

@interface Delegate : NSObject { NSTextField *said; NSProgressIndicator *bar; NSWindow *window; } @end
@implementation Delegate
- (void)say:(NSString *)s { [said setStringValue:s]; NSLog(@"gallery: %@", s); }
- (void)picked:(NSPopUpButton *)b { [self say:[NSString stringWithFormat:@"Pop-up: %@", [b titleOfSelectedItem]]]; }
- (void)segment:(NSSegmentedControl *)c { [self say:[NSString stringWithFormat:@"Segment %ld", [c selectedSegment]]]; }
- (void)slid:(NSControl *)c { [bar setDoubleValue:[c doubleValue]]; [self say:[NSString stringWithFormat:@"Value %.0f", [c doubleValue]]]; }
- (void)ticked:(NSButton *)b { [self say:[NSString stringWithFormat:@"State %ld", [b state]]]; }
- (void)pressed:(id)b { [self say:@"Pressed"]; }
- (void)chosen:(NSMenuItem *)i { [self say:[NSString stringWithFormat:@"Menu: %@", [i title]]]; }
- (NSStackView *)stack:(NSArray *)views down:(BOOL)down {
    NSStackView *s = [NSStackView stackViewWithViews:views];
    [s setOrientation:down]; [s setAlignment:down ? 5 : 10]; [s setSpacing:10];
    return s;
}
- (void)applicationDidFinishLaunching:(NSNotification *)n {
    extern void show_lists(void), show_grid(void), show_layers(void), show_words(void), show_dragging(void), check_runtime(void), show_playing(void), check_system(void), check_nearby(void);
    if (other == 'r') check_runtime();
    if (other == 's') check_system();
    if (other == 'n') check_nearby();
    if (other == 'p') { show_playing(); return; }
    if (other) { other == 'g' ? show_grid() : other == 'm' ? show_layers() : other == 'w' ? show_words() : other == 'd' ? show_dragging() : show_lists(); return; }
    window = [[NSWindow alloc] initWithContentRect:NSMakeRect(0, 0, 460, 700) styleMask:15 backing:2 defer:NO];
    [window setTitle:@"Control gallery"];
    said = [NSTextField labelWithString:@"Nothing yet"]; [said setFont:[NSFont boldSystemFontOfSize:17]];
    NSPopUpButton *up = [[NSPopUpButton alloc] initWithFrame:NSMakeRect(0, 0, 10, 10) pullsDown:NO];
    for (int i = 0; i < 5; i++) [up addItemWithTitle:(NSString *[]){@"Apple", @"Banana", @"Cherry", @"Dragon fruit", @"Elderberry"}[i]];
    [up setTarget:self]; [up setAction:@selector(picked:)];
    NSPopUpButton *down = [[NSPopUpButton alloc] initWithFrame:NSMakeRect(0, 0, 10, 10) pullsDown:YES];
    for (int i = 0; i < 3; i++) [down addItemWithTitle:(NSString *[]){@"Actions", @"Rename", @"Remove"}[i]];
    [down setTarget:self]; [down setAction:@selector(picked:)];
    NSSegmentedControl *seg = [NSSegmentedControl segmentedControlWithLabels:[NSArray arrayWithObjects:@"Day", @"Week", @"Month", nil] trackingMode:0 target:self action:@selector(segment:)];
    [seg setSelectedSegment:1];
    NSSlider *slider = [NSSlider sliderWithValue:40 minValue:0 maxValue:100 target:self action:@selector(slid:)];
    NSStepper *step = [NSStepper new]; [step setMaxValue:100]; [step setTarget:self]; [step setAction:@selector(slid:)];
    NSSwitch *toggle = [NSSwitch new]; [toggle setTarget:self]; [toggle setAction:@selector(ticked:)];
    bar = [NSProgressIndicator new]; [bar setIndeterminate:NO]; [bar setDoubleValue:40];
    NSProgressIndicator *spin = [NSProgressIndicator new]; [spin setStyle:1]; [spin startAnimation:0];
    NSButton *check = [NSButton checkboxWithTitle:@"Keep a copy" target:self action:@selector(ticked:)];
    NSButton *one = [NSButton radioButtonWithTitle:@"One" target:self action:@selector(ticked:)], *two = [NSButton radioButtonWithTitle:@"Two" target:self action:@selector(ticked:)];
    [one setState:1];
    NSButton *ok = [NSButton buttonWithTitle:@"Default" target:self action:@selector(pressed:)], *other = [NSButton buttonWithTitle:@"Another" target:self action:@selector(pressed:)];
    [ok setKeyEquivalent:@"\r"];
    NSMutableAttributedString *styled = [[NSMutableAttributedString alloc] initWithString:@"Plain, bold, coloured, underlined and struck out"];
    [styled addAttribute:NSFontAttributeName value:[NSFont systemFontOfSize:13] range:(NSRange){0, 48}];
    [styled addAttribute:NSFontAttributeName value:[NSFont boldSystemFontOfSize:13] range:(NSRange){7, 4}];
    [styled addAttribute:NSForegroundColorAttributeName value:[NSColor colorWithHue:0.08 saturation:0.8 brightness:1 alpha:1] range:(NSRange){13, 8}];
    [styled addAttribute:NSUnderlineStyleAttributeName value:[NSNumber numberWithInteger:1] range:(NSRange){23, 10}];
    [styled addAttribute:NSStrikethroughStyleAttributeName value:[NSNumber numberWithInteger:1] range:(NSRange){38, 10}];
    NSTextField *looks = [NSTextField labelWithString:@""]; [looks setAttributedStringValue:styled];
    NSTextField *field = [NSTextField textFieldWithString:@""]; [field setPlaceholderString:@"Type here"];
    NSSearchField *search = [NSSearchField new]; [search setPlaceholderString:@"Search"];
    NSTextField *long_ = [NSTextField wrappingLabelWithString:@"Right-click the rows below for a menu, with a submenu in it. The rows scroll, and this text wraps where the window makes it."];
    Rows *rows = [[Rows alloc] initWithFrame:NSMakeRect(0, 0, 400, 1052)];
    NSMenu *menu = [[NSMenu alloc] initWithTitle:@""], *more = [[NSMenu alloc] initWithTitle:@""];
    for (int i = 0; i < 3; i++) [[menu addItemWithTitle:(NSString *[]){@"Cut", @"Copy", @"Paste"}[i] action:@selector(chosen:) keyEquivalent:(NSString *[]){@"x", @"c", @"v"}[i]] setTarget:self];
    [menu addItem:[NSMenuItem separatorItem]];
    [[menu addItemWithTitle:@"Sort by" action:0 keyEquivalent:@""] setSubmenu:more];
    NSMenuItem *name = [more addItemWithTitle:@"Name" action:@selector(chosen:) keyEquivalent:@""]; [name setTarget:self]; [name setState:1];
    [[more addItemWithTitle:@"Size" action:@selector(chosen:) keyEquivalent:@""] setTarget:self];
    [rows setMenu:menu];
    NSScrollView *scroll = [NSScrollView new]; [scroll setHasVerticalScroller:YES]; [scroll setBorderType:1]; [scroll setDocumentView:rows];
#define ROW(...) [self stack:[NSArray arrayWithObjects:__VA_ARGS__, nil] down:NO]
    NSScrollView *page = [NSTextView scrollableTextView]; [page setBorderType:1];
    NSTextView *words = (NSTextView *)[page documentView];
    [words setString:@"A page of text to write in. It wraps, scrolls, selects with the pointer and undoes what was typed.\n\nSecond paragraph."];
    [words setAllowsUndo:YES];
    NSStackView *all = [self stack:[NSArray arrayWithObjects:said, ROW(up, down, seg), ROW(slider, step, toggle), ROW(bar, spin), ROW(check, one, two), ROW(field, search), ROW(other, ok), looks, long_, page, scroll, nil] down:YES];
    NSView *content = [[NSView alloc] initWithFrame:NSMakeRect(0, 0, 460, 700)];
    [content setMenu:0];
    [all setTranslatesAutoresizingMaskIntoConstraints:NO];
    [content addSubview:all];
    [window setContentView:content];
    [[(id<Anchor>)[all leadingAnchor] constraintEqualToAnchor:[content leadingAnchor] constant:20] setActive:YES];
    [[(id<Anchor>)[all trailingAnchor] constraintEqualToAnchor:[content trailingAnchor] constant:-20] setActive:YES];
    [[(id<Anchor>)[all topAnchor] constraintEqualToAnchor:[content topAnchor] constant:16] setActive:YES];
    [[(id<Anchor>)[all bottomAnchor] constraintEqualToAnchor:[content bottomAnchor] constant:-16] setActive:YES];
    [[(id<Anchor>)[slider widthAnchor] constraintEqualToConstant:200] setActive:YES];
    [[(id<Anchor>)[bar widthAnchor] constraintEqualToConstant:200] setActive:YES];
    [[(id<Anchor>)[field widthAnchor] constraintEqualToConstant:180] setActive:YES];
    [[(id<Anchor>)[search widthAnchor] constraintEqualToConstant:160] setActive:YES];
    [[(id<Anchor>)[scroll widthAnchor] constraintEqualToConstant:420] setActive:YES];
    [[(id<Anchor>)[page widthAnchor] constraintEqualToConstant:420] setActive:YES];
    [[(id<Anchor>)[page heightAnchor] constraintEqualToConstant:90] setActive:YES];
    [window center]; [window makeKeyAndOrderFront:0];
}
- (BOOL)applicationShouldTerminateAfterLastWindowClosed:(id)a { return YES; }
@end

int main(int argc, char **argv) {
    if (argc > 1) other = argv[1][0];
    NSApplication *app = [NSApplication sharedApplication];
    NSMenu *bar = [NSMenu new], *edit = [[NSMenu alloc] initWithTitle:@"Edit"];
    [[bar addItemWithTitle:@"Edit" action:0 keyEquivalent:@""] setSubmenu:edit];
    struct { NSString *title; SEL action; NSString *key; } items[] = {{@"Undo", @selector(undo:), @"z"}, {@"Redo", @selector(redo:), @"Z"}, {@"Cut", @selector(cut:), @"x"}, {@"Copy", @selector(copy:), @"c"}, {@"Paste", @selector(paste:), @"v"}, {@"Select All", @selector(selectAll:), @"a"}};
    for (int i = 0; i < 6; i++) [edit addItemWithTitle:items[i].title action:items[i].action keyEquivalent:items[i].key];
    [app setMainMenu:bar];
    [app setActivationPolicy:0];
    [app setDelegate:[Delegate new]];
    [app run];
    return 0;
}
