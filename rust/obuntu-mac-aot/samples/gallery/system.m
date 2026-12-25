// Checks what the system tells of kinds of files, and of this app's own; no window.
#import "appkit.h"

@interface NSObject (Same) - (BOOL)isEqual:(id)o; @end
@interface UTType : NSObject
+ (UTType *)typeWithIdentifier:(NSString *)s;
+ (UTType *)typeWithFilenameExtension:(NSString *)s;
+ (UTType *)typeWithMIMEType:(NSString *)s;
@property (readonly) NSString *identifier, *preferredFilenameExtension, *preferredMIMEType, *localizedDescription;
@property (readonly, getter=isDynamic) BOOL dynamic;
- (BOOL)conformsToType:(UTType *)t;
@end
extern UTType *const UTTypePNG, *const UTTypeImage, *const UTTypeText;
extern NSString *const kUTTypeGIF, *const kUTTagClassFilenameExtension;
extern BOOL UTTypeConformsTo(NSString *, NSString *);
extern NSString *UTTypeCreatePreferredIdentifierForTag(NSString *, NSString *, NSString *);

typedef struct { long value; int scale; unsigned flags; long epoch; } Time;
typedef struct { double x, y, w, h; } Area;
@interface SCStreamConfiguration : NSObject
@property unsigned long width;
@property Time minimumFrameInterval;
@property Area sourceRect;
@end
@interface SCDisplay : NSObject @property (readonly) unsigned displayID; @property (readonly) Area frame; @end
@interface SCShareableContent : NSObject
+ (void)getShareableContentWithCompletionHandler:(void (^)(SCShareableContent *, id))f;
@property (readonly) NSArray *displays, *windows;
@end
@interface SCContentFilter : NSObject
- (id)initWithDisplay:(SCDisplay *)d excludingWindows:(NSArray *)w;
@property (readonly) Area contentRect;
@property (readonly) float pointPixelScale;
@end
@interface NSRunLoop : NSObject + (NSRunLoop *)currentRunLoop; - (BOOL)runMode:(NSString *)m beforeDate:(id)d; @end
@interface NSDate : NSObject + (id)dateWithTimeIntervalSinceNow:(double)s; @end
@interface NSDistributedNotificationCenter : NSObject
+ (id)defaultCenter;
- (void)addObserver:(id)o selector:(SEL)s name:(NSString *)n object:(id)x suspensionBehavior:(unsigned long)b;
- (void)postNotificationName:(NSString *)n object:(id)o userInfo:(id)i deliverImmediately:(BOOL)y;
@end
@interface NSObject (Yes) - (BOOL)boolValue; @end
@interface NSObject (Keyed) - (id)objectForKey:(id)k; - (unsigned long)count; @end
extern id CGSessionCopyCurrentDictionary(void);
extern NSArray *CGWindowListCopyWindowInfo(unsigned, unsigned);
extern void *CFNotificationCenterGetLocalCenter(void);
extern void CFNotificationCenterAddObserver(void *, const void *, void (*)(void *, void *, NSString *, const void *, id), NSString *, const void *, long);
extern void CFNotificationCenterPostNotification(void *, NSString *, const void *, id, BOOL);
extern unsigned notify_register_check(const char *, int *), notify_check(int, int *), notify_post(const char *);
@interface Hearer : NSObject @end
static int heard;
@implementation Hearer - (void)hear:(id)n { heard++; } @end
static void heard_by_function(void *c, void *me, NSString *name, const void *o, id info) { if (me == &heard && [name isEqual:@"GalleryF"]) heard += 10; }
extern void *IOHIDManagerCreate(void *, unsigned), *CFRunLoopGetMain(void), *IOHIDDeviceGetProperty(void *, NSString *);
extern int IOHIDManagerOpen(void *, unsigned), IOHIDManagerClose(void *, unsigned);
extern void IOHIDManagerSetDeviceMatching(void *, id), IOHIDManagerScheduleWithRunLoop(void *, void *, NSString *);
extern void IOHIDManagerRegisterDeviceMatchingCallback(void *, void (*)(void *, int, void *, void *), void *);
extern id IOHIDManagerCopyDevices(void *);
extern double IOHIDValueGetScaledValue(void *, unsigned);
@interface GCController : NSObject + (NSArray *)controllers; + (void)startWirelessControllerDiscoveryWithCompletionHandler:(void (^)(void))f; @end
static unsigned long devices;
static void device_found(void *context, int result, void *manager, void *device) { if (context == &devices && !result && manager && IOHIDDeviceGetProperty(device, @"ProductID")) devices++; }
typedef struct { double a, b, c, d, tx, ty; } Turn;
typedef struct { double top, left, bottom, right; } Edges;
@interface NSMutableData : NSObject + (NSMutableData *)data; - (unsigned long)length; @end
@interface PDFDocument : NSObject - (id)initWithData:(id)d; - (unsigned long)pageCount; - (id)pageAtIndex:(unsigned long)i; @end
@interface NSObject (Page) - (NSRect)boundsForBox:(long)b; @end
@interface NSPrintInfo : NSObject + (NSPrintInfo *)sharedPrintInfo; @property NSSize paperSize; @property long orientation; @property double leftMargin; - (NSRect)imageablePageBounds; - (void *)PMPageFormat; @end
extern void *CGDataConsumerCreateWithCFData(id), *CGPDFContextCreate(void *, const Area *, id), *CGPDFDocumentCreateWithProvider(void *), *CGDataProviderCreateWithCFData(id), *CGPDFDocumentGetPage(void *, unsigned long);
extern void CGPDFContextBeginPage(void *, id), CGPDFContextEndPage(void *), CGPDFContextClose(void *), CGContextRelease(void *), CGContextSetRGBFillColor(void *, double, double, double, double), CGContextFillRect(void *, Area);
extern Area CGPDFPageGetBoxRect(void *, int);
extern Turn CGPDFPageGetDrawingTransform(void *, int, Area, int, BOOL);
extern int PMGetAdjustedPaperRect(void *, Edges *), PMSetScale(void *, double), PMPaperCreateCustom(void *, NSString *, NSString *, double, double, const Edges *, void **), PMPaperGetWidth(void *, double *), PMRelease(void *);
extern void exit(int);

static int wrong;
static void check(BOOL ok, const char *what) { if (!ok) { wrong++; NSLog(@"system: WRONG: %s", what); } }

void check_system(void) {
    UTType *png = [UTType typeWithFilenameExtension:@"PNG"], *mine = [UTType typeWithFilenameExtension:@"gallery"], *odd = [UTType typeWithFilenameExtension:@"zork"];
    check([png isEqual:UTTypePNG] && [png conformsToType:UTTypeImage] && ![png conformsToType:UTTypeText], "a picture's type");
    check([[UTType typeWithMIMEType:@"application/pdf"].identifier isEqual:@"com.adobe.pdf"], "a type by what the web calls it");
    check([mine.identifier isEqual:@"org.obuntu.gallery-file"] && [mine conformsToType:UTTypeText] && [mine.localizedDescription isEqual:@"Gallery file"], "the app's own type");
    check(odd.dynamic && [odd.preferredFilenameExtension isEqual:@"zork"] && [[UTType typeWithIdentifier:odd.identifier] isEqual:odd], "a type nobody declares");
    NSString *gif = UTTypeCreatePreferredIdentifierForTag(kUTTagClassFilenameExtension, @"gif", nil);
    check([gif isEqual:kUTTypeGIF] && UTTypeConformsTo(gif, @"public.image"), "types as text");
    SCStreamConfiguration *c = [SCStreamConfiguration new];
    c.minimumFrameInterval = (Time){ 1, 30, 1, 0 };
    c.sourceRect = (Area){ 1, 2, 3, 4 };
    Time t = c.minimumFrameInterval;
    check(t.value == 1 && t.scale == 30 && c.sourceRect.y == 2 && c.sourceRect.h == 4 && c.width == 1920, "how a screen is to be seen");
    __block int told = 0;
    [SCShareableContent getShareableContentWithCompletionHandler:^(SCShareableContent *s, id e) {
        SCDisplay *d = [s.displays objectAtIndex:0];
        SCContentFilter *f = [[SCContentFilter alloc] initWithDisplay:d excludingWindows:nil];
        check(!e && d.displayID == 1 && d.frame.w > 100 && f.contentRect.w == d.frame.w && f.pointPixelScale >= 1, "the displays");
        told = 1;
    }];
    for (int i = 0; i < 100 && !told; i++) [[NSRunLoop currentRunLoop] runMode:@"kCFRunLoopDefaultMode" beforeDate:[NSDate dateWithTimeIntervalSinceNow:0.02]];
    check(told, "being told of the displays");
    [[NSDistributedNotificationCenter defaultCenter] addObserver:[Hearer new] selector:@selector(hear:) name:@"GalleryN" object:@"me" suspensionBehavior:4];
    [[NSDistributedNotificationCenter defaultCenter] postNotificationName:@"GalleryN" object:@"you" userInfo:nil deliverImmediately:YES];
    CFNotificationCenterAddObserver(CFNotificationCenterGetLocalCenter(), &heard, heard_by_function, @"GalleryF", 0, 4);
    CFNotificationCenterPostNotification(CFNotificationCenterGetLocalCenter(), @"GalleryF", 0, 0, YES);
    Hearer *me = [Hearer new];
    [[NSDistributedNotificationCenter defaultCenter] addObserver:me selector:@selector(hear:) name:@"GalleryN" object:nil suspensionBehavior:4];
    [[NSDistributedNotificationCenter defaultCenter] postNotificationName:@"GalleryN" object:@"me" userInfo:nil deliverImmediately:YES];
    for (int i = 0; i < 100 && heard < 13; i++) [[NSRunLoop currentRunLoop] runMode:@"kCFRunLoopDefaultMode" beforeDate:[NSDate dateWithTimeIntervalSinceNow:0.02]];
    check(heard == 13, "hearing from apps");
    int token = 0, new = 0;
    check(!notify_register_check("org.obuntu.gallery", &token) && !notify_check(token, &new) && new && !notify_check(token, &new) && !new && !notify_post("org.obuntu.gallery") && !notify_check(token, &new) && new, "names of Darwin");
    id session = CGSessionCopyCurrentDictionary();
    check([[session objectForKey:@"kCGSSessionOnConsoleKey"] boolValue] && CGWindowListCopyWindowInfo(1, 0), "who sits at the screen");
    void *hid = IOHIDManagerCreate(0, 0);
    IOHIDManagerRegisterDeviceMatchingCallback(hid, device_found, &devices);
    IOHIDManagerScheduleWithRunLoop(hid, CFRunLoopGetMain(), @"kCFRunLoopDefaultMode");
    IOHIDManagerSetDeviceMatching(hid, nil);
    check(!IOHIDManagerOpen(hid, 0), "opening the input devices");
    unsigned long there = [IOHIDManagerCopyDevices(hid) count];
    __block int looked = 0;
    [GCController startWirelessControllerDiscoveryWithCompletionHandler:^{ looked = 1; }];
    for (int i = 0; i < 100 && (devices < there || !looked); i++) [[NSRunLoop currentRunLoop] runMode:@"kCFRunLoopDefaultMode" beforeDate:[NSDate dateWithTimeIntervalSinceNow:0.02]];
    check(devices == there && looked && [GCController controllers], "being told of the input devices");
    NSLog(@"system: %lu input devices, %lu controllers", there, (unsigned long)[[GCController controllers] count]);
    IOHIDManagerClose(hid, 0);
    NSMutableData *pdf = [NSMutableData data];
    Area sheet = { 0, 0, 200, 100 };
    void *drawing = CGPDFContextCreate(CGDataConsumerCreateWithCFData(pdf), &sheet, nil);
    CGPDFContextBeginPage(drawing, nil);
    CGContextSetRGBFillColor(drawing, 1, 0, 0, 1);
    CGContextFillRect(drawing, (Area){ 0, 0, 100, 50 });
    CGPDFContextEndPage(drawing); CGPDFContextClose(drawing); CGContextRelease(drawing);
    void *page = CGPDFDocumentGetPage(CGPDFDocumentCreateWithProvider(CGDataProviderCreateWithCFData(pdf)), 1);
    Turn fit = CGPDFPageGetDrawingTransform(page, 0, (Area){ 0, 0, 100, 100 }, 0, YES);
    PDFDocument *kit = [[PDFDocument alloc] initWithData:pdf];
    check(CGPDFPageGetBoxRect(page, 0).w == 200 && fit.a == 0.5 && fit.ty == 25 && [kit pageCount] == 1 && [[kit pageAtIndex:0] boundsForBox:0].size.height == 100, "a PDF");
    NSPrintInfo *info = [NSPrintInfo sharedPrintInfo];
    info.paperSize = (NSSize){ 842, 595 };
    Edges paper; void *own; double wide = 0;
    PMSetScale([info PMPageFormat], 50);
    check(info.orientation == 1 && info.leftMargin == 72 && [info imageablePageBounds].size.width == 806 && !PMGetAdjustedPaperRect([info PMPageFormat], &paper) && paper.top == -36 && paper.right == 1648, "the paper");
    check(!PMPaperCreateCustom(0, @"id", @"name", 300, 400, &paper, &own) && !PMPaperGetWidth(own, &wide) && wide == 300 && !PMRelease(own), "an app's own paper");
    NSLog(@"system: %d wrong", wrong);
    exit(wrong != 0);
}
