// The little of AppKit that the gallery uses, as there are no Apple headers here.
#include <stdbool.h>
typedef double CGFloat; typedef long NSInteger; typedef unsigned long NSUInteger; typedef signed char BOOL_;
#if defined(__arm64__)
typedef bool BOOL;
#else
typedef signed char BOOL;
#endif
#define nil ((id)0)
#define YES ((BOOL)1)
#define NO ((BOOL)0)
typedef struct { CGFloat x, y; } NSPoint; typedef struct { CGFloat width, height; } NSSize;
typedef struct { NSPoint origin; NSSize size; } NSRect;
static inline NSRect NSMakeRect(CGFloat x, CGFloat y, CGFloat w, CGFloat h) { return (NSRect){{x, y}, {w, h}}; }
@class NSToolbar, NSString, NSArray, NSMenu, NSMenuItem, NSColor, NSFont, NSEvent, NSView, NSScrollView, NSLayoutConstraint, NSNotification, NSImage;
__attribute__((objc_root_class)) @interface NSObject { Class isa; }
+ (instancetype)alloc; + (instancetype)new; - (instancetype)init; + (Class)class; - (instancetype)retain; - (void)release;
@end
@interface NSString : NSObject + (NSString *)stringWithFormat:(NSString *)f, ...; - (BOOL)isEqualToString:(NSString *)s; - (void)drawAtPoint:(NSPoint)p withAttributes:(id)a; @end
@interface NSConstantString : NSString @end
@interface NSArray : NSObject - (NSUInteger)count; - (id)objectAtIndex:(NSUInteger)i; - (id)firstObject; + (NSArray *)arrayWithObjects:(id)o, ... __attribute__((sentinel)); @end
@interface NSColor : NSObject + (NSColor *)colorWithHue:(CGFloat)h saturation:(CGFloat)s brightness:(CGFloat)b alpha:(CGFloat)a; + (NSColor *)labelColor; - (void)set; @end
@interface NSFont : NSObject + (NSFont *)systemFontOfSize:(CGFloat)s; + (NSFont *)boldSystemFontOfSize:(CGFloat)s; @end
typedef struct { NSUInteger location, length; } NSRange;
@interface NSNumber : NSObject + (NSNumber *)numberWithInteger:(NSInteger)i; @end
@interface NSMutableDictionary : NSObject + (NSMutableDictionary *)dictionary; - (void)setObject:(id)o forKey:(id)k; @end
@interface NSMutableAttributedString : NSObject - (instancetype)initWithString:(NSString *)s; - (void)addAttribute:(NSString *)n value:(id)v range:(NSRange)r; @end
extern NSString *const NSFontAttributeName, *const NSForegroundColorAttributeName, *const NSUnderlineStyleAttributeName, *const NSStrikethroughStyleAttributeName;
@interface NSMenu : NSObject - (instancetype)initWithTitle:(NSString *)t; - (NSMenuItem *)addItemWithTitle:(NSString *)t action:(SEL)a keyEquivalent:(NSString *)k; - (void)addItem:(NSMenuItem *)i; @end
@interface NSMenuItem : NSObject + (NSMenuItem *)separatorItem; - (void)setSubmenu:(NSMenu *)m; - (void)setTarget:(id)t; - (void)setState:(NSInteger)s; - (NSString *)title; @end
@interface NSResponder : NSObject @end
@interface NSView : NSResponder
- (instancetype)initWithFrame:(NSRect)r; - (void)addSubview:(NSView *)v; - (void)setIdentifier:(NSString *)i; - (void)setAutoresizingMask:(NSUInteger)m; - (void)setFrame:(NSRect)r; - (void)setMenu:(NSMenu *)m; - (void)setNeedsDisplay:(BOOL)b;
- (void)setTranslatesAutoresizingMaskIntoConstraints:(BOOL)b; - (NSRect)bounds; - (NSRect)visibleRect; - (id)leadingAnchor; - (id)trailingAnchor; - (id)topAnchor; - (id)bottomAnchor; - (id)widthAnchor; - (id)heightAnchor;
@end
@interface NSControl : NSView - (void)setTarget:(id)t; - (void)setAction:(SEL)a; - (double)doubleValue; - (void)setDoubleValue:(double)d; - (NSInteger)integerValue; - (void)setStringValue:(NSString *)s; - (NSString *)stringValue; - (void)setFont:(NSFont *)f; @end
@interface NSButton : NSControl + (instancetype)buttonWithTitle:(NSString *)t target:(id)o action:(SEL)a; + (instancetype)checkboxWithTitle:(NSString *)t target:(id)o action:(SEL)a; + (instancetype)radioButtonWithTitle:(NSString *)t target:(id)o action:(SEL)a; - (NSInteger)state; - (void)setState:(NSInteger)s; - (void)setKeyEquivalent:(NSString *)k; @end
@interface NSPopUpButton : NSButton - (instancetype)initWithFrame:(NSRect)r pullsDown:(BOOL)p; - (void)addItemWithTitle:(NSString *)t; - (NSString *)titleOfSelectedItem; - (NSMenu *)menu; @end
@interface NSSegmentedControl : NSControl + (instancetype)segmentedControlWithLabels:(NSArray *)l trackingMode:(NSUInteger)m target:(id)t action:(SEL)a; - (NSInteger)selectedSegment; - (void)setSelectedSegment:(NSInteger)i; @end
@interface NSSlider : NSControl + (instancetype)sliderWithValue:(double)v minValue:(double)a maxValue:(double)b target:(id)t action:(SEL)s; @end
@interface NSStepper : NSControl - (void)setMaxValue:(double)v; @end
@interface NSSwitch : NSControl - (NSInteger)state; @end
@interface NSTextField : NSControl + (instancetype)labelWithString:(NSString *)s; + (instancetype)textFieldWithString:(NSString *)s; + (instancetype)wrappingLabelWithString:(NSString *)s; - (void)setPlaceholderString:(NSString *)s; - (void)setAttributedStringValue:(id)s; @end
@interface NSSearchField : NSTextField @end
@interface NSProgressIndicator : NSView - (void)setIndeterminate:(BOOL)b; - (void)setStyle:(NSUInteger)s; - (void)setDoubleValue:(double)d; - (void)startAnimation:(id)s; @end
@interface NSBox : NSView - (void)setTitle:(NSString *)t; - (NSView *)contentView; @end
@interface NSStackView : NSView + (instancetype)stackViewWithViews:(NSArray *)v; - (void)setOrientation:(NSInteger)o; - (void)setAlignment:(NSInteger)a; - (void)setSpacing:(CGFloat)s; - (void)addArrangedSubview:(NSView *)v; @end
@interface NSScrollView : NSView - (void)setDocumentView:(NSView *)v; - (NSView *)documentView; - (void)setHasVerticalScroller:(BOOL)b; - (void)setHasHorizontalScroller:(BOOL)b; - (void)setBorderType:(NSUInteger)b; @end
@interface NSTextView : NSView + (NSScrollView *)scrollableTextView; - (void)setString:(NSString *)s; - (void)setAllowsUndo:(BOOL)b; @end
@interface NSTableColumn : NSObject - (instancetype)initWithIdentifier:(NSString *)i; - (NSString *)identifier; - (void)setTitle:(NSString *)t; - (void)setWidth:(CGFloat)w; - (void)setSortDescriptorPrototype:(id)d; @end
@interface NSTableHeaderView : NSView @end
@interface NSTableCellView : NSView @end
@interface NSTableView : NSControl - (void)addTableColumn:(NSTableColumn *)c; - (void)setDataSource:(id)d; - (void)setDelegate:(id)d; - (void)setHeaderView:(NSTableHeaderView *)h; - (void)setRowHeight:(CGFloat)h; - (void)setAllowsMultipleSelection:(BOOL)b; - (void)setUsesAlternatingRowBackgroundColors:(BOOL)b; - (void)setStyle:(NSInteger)s; - (id)makeViewWithIdentifier:(NSString *)i owner:(id)o; - (NSInteger)selectedRow; - (void)reloadData; - (NSArray *)sortDescriptors; @end
@interface NSOutlineView : NSTableView - (void)expandItem:(id)i; - (void)setOutlineTableColumn:(NSTableColumn *)c; @end
@interface NSSortDescriptor : NSObject + (instancetype)sortDescriptorWithKey:(NSString *)k ascending:(BOOL)a; - (BOOL)ascending; @end
@interface NSWindow : NSResponder - (instancetype)initWithContentRect:(NSRect)r styleMask:(NSUInteger)m backing:(NSUInteger)b defer:(BOOL)d; - (void)setTitle:(NSString *)t; - (void)setContentView:(NSView *)v; - (void)setContentViewController:(id)c; - (void)setToolbar:(NSToolbar *)t; - (void)makeKeyAndOrderFront:(id)s; - (void)center; @end
@interface NSApplication : NSResponder + (NSApplication *)sharedApplication; - (void)setActivationPolicy:(NSInteger)p; - (void)run; - (void)setDelegate:(id)d; - (void)setMainMenu:(NSMenu *)m; @end
@interface NSViewController : NSResponder - (void)setView:(NSView *)v; - (NSView *)view; @end
@interface NSSplitViewItem : NSObject + (instancetype)sidebarWithViewController:(NSViewController *)c; + (instancetype)splitViewItemWithViewController:(NSViewController *)c; @end
@interface NSSplitViewController : NSViewController - (void)addSplitViewItem:(NSSplitViewItem *)i; @end
@interface NSToolbar : NSObject - (instancetype)initWithIdentifier:(NSString *)i; - (void)setDelegate:(id)d; @end
@interface NSToolbarItem : NSObject - (instancetype)initWithItemIdentifier:(NSString *)i; - (void)setLabel:(NSString *)l; - (void)setTitle:(NSString *)t; - (void)setBordered:(BOOL)b; - (void)setTarget:(id)t; - (void)setAction:(SEL)a; @end
@interface NSMenuToolbarItem : NSToolbarItem - (void)setMenu:(NSMenu *)m; @end
@interface NSSearchToolbarItem : NSToolbarItem @end
@interface NSBezierPath : NSObject + (void)fillRect:(NSRect)r; @end
@protocol Anchor - (NSLayoutConstraint *)constraintEqualToAnchor:(id)a constant:(CGFloat)c; - (NSLayoutConstraint *)constraintEqualToConstant:(CGFloat)c; @end
@interface NSLayoutConstraint : NSObject - (void)setActive:(BOOL)b; @end
extern void NSLog(NSString *f, ...);
