// The little of AppKit that the gallery uses, as there are no Apple headers here.
#include <stdbool.h>
typedef double CGFloat; typedef long NSInteger; typedef unsigned long NSUInteger; typedef signed char BOOL_;
#if defined(__arm64__)
typedef bool BOOL;
#else
typedef signed char BOOL;
#endif
typedef unsigned char uint8_t; typedef unsigned int uint32_t; typedef unsigned long size_t;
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
@interface NSColor : NSObject + (NSColor *)colorWithHue:(CGFloat)h saturation:(CGFloat)s brightness:(CGFloat)b alpha:(CGFloat)a; + (NSColor *)labelColor; - (void)set; - (struct CGColor *)CGColor; + (NSColor *)controlAccentColor; + (NSColor *)windowBackgroundColor; @end
@interface NSFont : NSObject + (NSFont *)systemFontOfSize:(CGFloat)s; + (NSFont *)boldSystemFontOfSize:(CGFloat)s; @end
typedef struct { NSUInteger location, length; } NSRange;
@interface NSNumber : NSObject + (NSNumber *)numberWithInteger:(NSInteger)i; + (NSNumber *)numberWithDouble:(double)d; @end
@interface NSMutableDictionary : NSObject + (NSMutableDictionary *)dictionary; - (void)setObject:(id)o forKey:(id)k; @end
@interface NSMutableAttributedString : NSObject - (instancetype)initWithString:(NSString *)s; - (void)addAttribute:(NSString *)n value:(id)v range:(NSRange)r; - (NSUInteger)length; @end
extern NSString *const NSFontAttributeName, *const NSForegroundColorAttributeName, *const NSUnderlineStyleAttributeName, *const NSStrikethroughStyleAttributeName;
@interface NSMenu : NSObject - (instancetype)initWithTitle:(NSString *)t; - (NSMenuItem *)addItemWithTitle:(NSString *)t action:(SEL)a keyEquivalent:(NSString *)k; - (void)addItem:(NSMenuItem *)i; @end
@interface NSMenuItem : NSObject + (NSMenuItem *)separatorItem; - (void)setSubmenu:(NSMenu *)m; - (void)setTarget:(id)t; - (void)setState:(NSInteger)s; - (NSString *)title; @end
@interface NSResponder : NSObject @end
@interface NSView : NSResponder
- (instancetype)initWithFrame:(NSRect)r; - (void)addSubview:(NSView *)v; - (void)setIdentifier:(NSString *)i; - (void)setAutoresizingMask:(NSUInteger)m; - (void)setFrame:(NSRect)r; - (void)setMenu:(NSMenu *)m; - (void)setNeedsDisplay:(BOOL)b; - (void)setAlphaValue:(CGFloat)a; - (id)animator; - (void)setWantsLayer:(BOOL)b; - (id)layer; - (void)registerForDraggedTypes:(NSArray *)t; - (id)beginDraggingSessionWithItems:(NSArray *)i event:(NSEvent *)e source:(id)s;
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
@interface NSTableView : NSControl - (void)addTableColumn:(NSTableColumn *)c; - (void)setDataSource:(id)d; - (void)setDelegate:(id)d; - (void)setHeaderView:(NSTableHeaderView *)h; - (void)setRowHeight:(CGFloat)h; - (void)setAllowsMultipleSelection:(BOOL)b; - (void)setUsesAlternatingRowBackgroundColors:(BOOL)b; - (void)setStyle:(NSInteger)s; - (id)makeViewWithIdentifier:(NSString *)i owner:(id)o; - (NSInteger)selectedRow; - (void)reloadData; - (NSArray *)sortDescriptors; - (void)setDropRow:(NSInteger)r dropOperation:(NSUInteger)o; - (void)setDraggingSourceOperationMask:(NSUInteger)m forLocal:(BOOL)l; @end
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
@interface NSBezierPath : NSObject + (void)fillRect:(NSRect)r; + (instancetype)bezierPathWithRoundedRect:(NSRect)r xRadius:(CGFloat)x yRadius:(CGFloat)y; - (void)fill; - (void)stroke; - (void)setLineWidth:(CGFloat)w; @end
@protocol Anchor - (NSLayoutConstraint *)constraintEqualToAnchor:(id)a constant:(CGFloat)c; - (NSLayoutConstraint *)constraintEqualToConstant:(CGFloat)c; @end
@interface NSLayoutConstraint : NSObject - (void)setActive:(BOOL)b; @end
extern void NSLog(NSString *f, ...);
typedef struct { CGFloat top, leading, bottom, trailing; } NSDirectionalEdgeInsets;
@interface NSSet : NSObject + (NSSet *)setWithObject:(id)o; + (NSSet *)setWithArray:(NSArray *)a; - (NSUInteger)count; - (id)anyObject; - (NSArray *)allObjects; @end
@interface NSMutableArray : NSArray + (NSMutableArray *)array; - (void)addObject:(id)o; - (void)insertObject:(id)o atIndex:(NSUInteger)i; - (void)removeObjectAtIndex:(NSUInteger)i; @end
@interface NSIndexPath : NSObject + (instancetype)indexPathForItem:(NSInteger)i inSection:(NSInteger)s; - (NSInteger)item; - (NSInteger)section; @end
@interface NSCollectionViewLayout : NSObject @end
@interface NSCollectionViewItem : NSViewController - (BOOL)isSelected; - (void)setSelected:(BOOL)b; @end
@interface NSCollectionView : NSView
- (void)setCollectionViewLayout:(NSCollectionViewLayout *)l; - (void)setDataSource:(id)d; - (void)setDelegate:(id)d; - (void)setSelectable:(BOOL)b; - (void)setAllowsMultipleSelection:(BOOL)b;
- (void)registerClass:(Class)c forItemWithIdentifier:(NSString *)i; - (void)registerClass:(Class)c forSupplementaryViewOfKind:(NSString *)k withIdentifier:(NSString *)i;
- (id)makeItemWithIdentifier:(NSString *)i forIndexPath:(NSIndexPath *)p; - (id)makeSupplementaryViewOfKind:(NSString *)k withIdentifier:(NSString *)i forIndexPath:(NSIndexPath *)p;
- (void)insertItemsAtIndexPaths:(NSSet *)p; - (void)deleteItemsAtIndexPaths:(NSSet *)p; - (NSSet *)selectionIndexPaths; - (void)reloadData; - (void)performBatchUpdates:(void (^)(void))u completionHandler:(void (^)(BOOL))d;
@end
@interface NSCollectionLayoutDimension : NSObject + (instancetype)fractionalWidthDimension:(CGFloat)f; + (instancetype)fractionalHeightDimension:(CGFloat)f; + (instancetype)absoluteDimension:(CGFloat)f; + (instancetype)estimatedDimension:(CGFloat)f; @end
@interface NSCollectionLayoutSize : NSObject + (instancetype)sizeWithWidthDimension:(NSCollectionLayoutDimension *)w heightDimension:(NSCollectionLayoutDimension *)h; @end
@interface NSCollectionLayoutItem : NSObject + (instancetype)itemWithLayoutSize:(NSCollectionLayoutSize *)s; - (void)setContentInsets:(NSDirectionalEdgeInsets)i; @end
@interface NSCollectionLayoutGroup : NSCollectionLayoutItem + (instancetype)horizontalGroupWithLayoutSize:(NSCollectionLayoutSize *)s subitems:(NSArray *)i; @end
@interface NSCollectionLayoutBoundarySupplementaryItem : NSCollectionLayoutItem + (instancetype)boundarySupplementaryItemWithLayoutSize:(NSCollectionLayoutSize *)s elementKind:(NSString *)k alignment:(NSInteger)a; - (void)setPinToVisibleBounds:(BOOL)b; @end
@interface NSCollectionLayoutSection : NSObject + (instancetype)sectionWithGroup:(NSCollectionLayoutGroup *)g; - (void)setContentInsets:(NSDirectionalEdgeInsets)i; - (void)setOrthogonalScrollingBehavior:(NSInteger)b; - (void)setBoundarySupplementaryItems:(NSArray *)i; - (void)setInterGroupSpacing:(CGFloat)s; @end
@interface NSCollectionViewCompositionalLayout : NSCollectionViewLayout - (instancetype)initWithSectionProvider:(NSCollectionLayoutSection *(^)(NSInteger, id))p; @end
typedef struct CGPath *CGPathRef; typedef struct CGColor *CGColorRef;
typedef struct { CGFloat m11, m12, m13, m14, m21, m22, m23, m24, m31, m32, m33, m34, m41, m42, m43, m44; } CATransform3D;
extern CGPathRef CGPathCreateWithEllipseInRect(NSRect r, const void *m); extern CATransform3D CATransform3DMakeRotation(CGFloat a, CGFloat x, CGFloat y, CGFloat z);
@interface CAAnimation : NSObject - (void)setDuration:(double)d; - (void)setRepeatCount:(float)n; - (void)setAutoreverses:(BOOL)b; - (void)setDelegate:(id)d; @end
@interface CABasicAnimation : CAAnimation + (instancetype)animationWithKeyPath:(NSString *)k; - (void)setFromValue:(id)v; - (void)setToValue:(id)v; @end
@interface CAKeyframeAnimation : CAAnimation + (instancetype)animationWithKeyPath:(NSString *)k; - (void)setPath:(CGPathRef)p; @end
@interface CALayer : NSObject + (instancetype)layer; - (void)setFrame:(NSRect)r; - (void)setBackgroundColor:(CGColorRef)c; - (void)setCornerRadius:(CGFloat)r; - (void)setBorderWidth:(CGFloat)w; - (void)setBorderColor:(CGColorRef)c; - (void)setMasksToBounds:(BOOL)b; - (void)setOpacity:(float)o; - (void)addSublayer:(CALayer *)l; - (void)setMask:(CALayer *)l; - (void)setTransform:(CATransform3D)t;
- (void)setShadowOpacity:(float)o; - (void)setShadowRadius:(CGFloat)r; - (void)setShadowOffset:(NSSize)s; - (void)addAnimation:(CAAnimation *)a forKey:(NSString *)k; - (void)setValue:(id)v forKeyPath:(NSString *)k; @end
@interface CAGradientLayer : CALayer - (void)setColors:(NSArray *)c; - (void)setStartPoint:(NSPoint)p; - (void)setEndPoint:(NSPoint)p; @end
@interface CAShapeLayer : CALayer - (void)setPath:(CGPathRef)p; - (void)setFillColor:(CGColorRef)c; - (void)setStrokeColor:(CGColorRef)c; - (void)setLineWidth:(CGFloat)w; - (void)setStrokeEnd:(CGFloat)e; - (void)setLineCap:(NSString *)c; @end
@interface CATextLayer : CALayer - (void)setString:(id)s; - (void)setFontSize:(CGFloat)s; - (void)setForegroundColor:(CGColorRef)c; - (void)setAlignmentMode:(NSString *)m; @end
@interface CAReplicatorLayer : CALayer - (void)setInstanceCount:(NSInteger)n; - (void)setInstanceTransform:(CATransform3D)t; - (void)setInstanceAlphaOffset:(float)a; @end
@interface NSAnimationContext : NSObject + (void)runAnimationGroup:(void (^)(NSAnimationContext *))b completionHandler:(void (^)(void))d; - (void)setDuration:(double)d; @end
@interface NSPopover : NSResponder - (void)setContentViewController:(NSViewController *)c; - (void)setBehavior:(NSInteger)b; - (void)setDelegate:(id)d; - (void)showRelativeToRect:(NSRect)r ofView:(NSView *)v preferredEdge:(NSUInteger)e; - (void)performClose:(id)s; - (BOOL)isShown; @end
@interface NSGraphicsContext : NSObject + (NSGraphicsContext *)currentContext; - (void *)CGContext; @end
@interface NSPasteboard : NSObject - (NSString *)stringForType:(NSString *)t; - (NSArray *)types; - (NSArray *)readObjectsForClasses:(NSArray *)c options:(id)o; @end
@interface NSPasteboardItem : NSObject - (BOOL)setString:(NSString *)s forType:(NSString *)t; @end
@interface NSURL : NSObject - (NSString *)path; - (NSString *)lastPathComponent; @end
@interface NSImage : NSObject + (instancetype)imageWithSize:(NSSize)s flipped:(BOOL)f drawingHandler:(BOOL (^)(NSRect))h; @end
@interface NSDraggingItem : NSObject - (instancetype)initWithPasteboardWriter:(id)w; - (void)setDraggingFrame:(NSRect)r contents:(id)c; @end
@protocol NSDraggingInfo - (NSPasteboard *)draggingPasteboard; - (NSUInteger)draggingSourceOperationMask; - (NSPoint)draggingLocation; - (id)draggingSource; @end
