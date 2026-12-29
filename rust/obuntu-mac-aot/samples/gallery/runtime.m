// Checks what the Objective-C runtime tells of this program and blocks as methods; no window.
#import "appkit.h"

typedef void (*IMP)(void);
typedef struct objc_method *Method;
typedef struct { SEL name; const char *types; } Description;
typedef struct { double a, b, c, d, e; } Large;
extern id objc_getClass(const char *);
extern Class objc_allocateClassPair(Class, const char *, unsigned long);
extern void objc_registerClassPair(Class);
extern BOOL class_addMethod(Class, SEL, IMP, const char *);
extern IMP imp_implementationWithBlock(id);
extern id imp_getBlock(IMP);
extern BOOL imp_removeBlock(IMP);
extern Method class_getInstanceMethod(Class, SEL);
extern unsigned method_getNumberOfArguments(Method);
extern IMP method_setImplementation(Method, IMP);
extern Description protocol_getMethodDescription(Protocol *, SEL, BOOL, BOOL);
extern Description *protocol_copyMethodDescriptionList(Protocol *, BOOL, BOOL, unsigned *);
extern void **protocol_copyPropertyList(Protocol *, unsigned *);
extern const char *property_getName(void *);
extern const char *_protocol_getMethodTypeEncoding(Protocol *, SEL, BOOL, BOOL);
extern int strcmp(const char *, const char *);
extern void exit(int);

typedef struct dispatch_s *Queue;
extern Queue dispatch_queue_create(const char *, void *), dispatch_get_global_queue(long, unsigned long), dispatch_group_create(void);
extern struct { long opaque; } _dispatch_queue_attr_concurrent;
extern void dispatch_set_target_queue(Queue, Queue), dispatch_async(Queue, void (^)(void)), dispatch_sync(Queue, void (^)(void)), dispatch_barrier_async(Queue, void (^)(void));
extern void dispatch_group_async(Queue, Queue, void (^)(void)), dispatch_apply(size_t, Queue, void (^)(size_t)), dispatch_after(unsigned long, Queue, void (^)(void)), dispatch_once(long *, void (^)(void));
extern long dispatch_group_wait(Queue, unsigned long);
extern unsigned long dispatch_time(unsigned long, long);
extern void dispatch_queue_set_specific(Queue, void *, void *, void (*)(void *)), *dispatch_get_specific(void *), dispatch_async_f(Queue, void *, void (*)(void *));
extern int usleep(unsigned);

@protocol Older - (void)older:(NSString *)s; @end
@protocol Told <Older>
@property (readonly) NSString *title;
- (double)half:(double)x of:(int)n;
+ (id)make;
@optional
- (void)maybe;
@end
@interface Teller : NSObject <Told> @end
@implementation Teller
- (NSString *)title { return @"title"; }
- (double)half:(double)x of:(int)n { return x / 2 + n; }
+ (id)make { return [[self alloc] init]; }
- (void)older:(NSString *)s {}
@end
@interface NSObject (Made)
- (BOOL)conformsToProtocol:(Protocol *)p;
- (double)add:(double)x and:(long)n;
- (Large)large:(double)x;
- (NSRect)grown:(NSRect)r by:(double)d;
- (long)many:(long)a :(long)b :(long)c :(long)d :(long)e :(long)f :(long)g :(long)h;
@end

static int wrong;
static void check(BOOL ok, const char *what) { if (!ok) { wrong++; NSLog(@"runtime: WRONG: %s", what); } }

static int twice(int x) { return 2 * x; }
static void add_one(void *n) { __sync_fetch_and_add((int *)n, 1); }
static void check_queues(void) {
    Queue base = dispatch_queue_create("base", 0), all[3] = {dispatch_queue_create("a", 0), dispatch_queue_create("b", 0), dispatch_queue_create("c", &_dispatch_queue_attr_concurrent)};
    static char key;
    static int inside, wrong_at_once, done, told, plain;
    dispatch_queue_set_specific(base, &key, &key, 0);
    for (int i = 0; i < 3; i++) dispatch_set_target_queue(all[i], base);
    Queue group = dispatch_group_create();
    for (int i = 0; i < 300; i++) {
        int mine = twice(i); // The block keeps it, wherever the stack goes.
        dispatch_group_async(group, all[i % 3], ^{
            if (__sync_fetch_and_add(&inside, 1)) wrong_at_once++;
            if (dispatch_get_specific(&key) == &key) told++;
            done += mine; usleep(20);
            __sync_fetch_and_sub(&inside, 1);
        });
    }
    __block int now = 0;
    for (int i = 0; i < 50; i++) dispatch_sync(all[i % 3], ^{ if (__sync_fetch_and_add(&inside, 1)) wrong_at_once++; now++; __sync_fetch_and_sub(&inside, 1); });
    check(!dispatch_group_wait(group, dispatch_time(0, 20000000000)), "the group is done in time");
    check(done == 300 * 299 && told == 300 && now == 50, "what the blocks were given");
    check(!wrong_at_once, "queues that share a target take turns");
    static int numbers[500]; int *counts = numbers;
    dispatch_apply(500, dispatch_get_global_queue(0, 0), ^(size_t i) { counts[i] += i + 1; });
    int right = 0; for (int i = 0; i < 500; i++) right += counts[i] == i + 1;
    check(right == 500, "each once");
    static long once; static int made;
    dispatch_apply(16, dispatch_get_global_queue(0, 0), ^(size_t i) { dispatch_once(&once, ^{ usleep(20000); made = 1; }); if (!made) wrong_at_once++; });
    check(!wrong_at_once, "once is over before others go on");
    for (int i = 0; i < 20; i++) dispatch_async_f(all[i % 3], &plain, add_one);
    __block int later_ = 0;
    dispatch_after(dispatch_time(0, 30000000), all[0], ^{ later_ = 1; });
    check(!later_, "not yet"); for (int i = 0; i < 2000 && !(later_ && plain == 20); i++) usleep(1000);
    check(later_ && plain == 20, "later, and plain functions");
}

void check_runtime(void) {
    check_queues();
    Protocol *p = @protocol(Told);
    Description d = protocol_getMethodDescription(p, @selector(half:of:), YES, YES);
    check(d.name == @selector(half:of:) && d.types && d.types[0] == 'd', "a required method");
    check(!protocol_getMethodDescription(p, @selector(half:of:), NO, YES).name, "it is not optional");
    check(protocol_getMethodDescription(p, @selector(maybe), NO, YES).name != 0, "an optional method");
    check(protocol_getMethodDescription(p, @selector(make), YES, NO).name != 0, "a class method");
    check(protocol_getMethodDescription(p, @selector(older:), YES, YES).name != 0, "a method of a protocol in it");
    unsigned n = 0;
    protocol_copyMethodDescriptionList(p, YES, YES, &n);
    check(n == 2, "how many there are");
    void **all = protocol_copyPropertyList(p, &n);
    check(n == 1 && !strcmp(property_getName(all[0]), "title"), "a property");
    const char *full = _protocol_getMethodTypeEncoding(@protocol(Older), @selector(older:), YES, YES);
    check(full && !strcmp(full, "v24@0:8@\"NSString\"16"), "full types");
    check([[Teller make] conformsToProtocol:p], "conforming");

    Class c = objc_allocateClassPair(objc_getClass("NSObject"), "Made", 0);
    objc_registerClassPair(c);
    double base = 0.5;
    class_addMethod(c, @selector(add:and:), imp_implementationWithBlock(^double(id me, double x, long m) { return base + x + m; }), "d@:dq");
    class_addMethod(c, @selector(large:), imp_implementationWithBlock(^Large(id me, double x) { return (Large){x, base, 3, 4, me != 0}; }), "{Large=ddddd}@:d");
    class_addMethod(c, @selector(grown:by:), imp_implementationWithBlock(^NSRect(id me, NSRect r, double by) { r.origin.x -= by; r.size.width += 2 * by; return r; }), "{CGRect={CGPoint=dd}{CGSize=dd}}@:{CGRect={CGPoint=dd}{CGSize=dd}}d");
    class_addMethod(c, @selector(many::::::::), imp_implementationWithBlock(^long(id me, long a, long b, long c, long d, long e, long f, long g, long h) { return a + b * 10 + c * 100 + d * 1000 + e * 10000 + f * 100000 + g * 1000000 + h * 10000000; }), "q@:qqqqqqqq");
    id o = [[(id)c alloc] init];
    check([o add:0.25 and:7] == 7.75, "a block with a decimal");
    Large l = [o large:9];
    check(l.a == 9 && l.b == 0.5 && l.d == 4 && l.e == 1, "a block with a large result");
    NSRect r = [o grown:NSMakeRect(10, 20, 30, 40) by:1.5];
    check(r.origin.x == 8.5 && r.origin.y == 20 && r.size.width == 33 && r.size.height == 40, "a block with rectangles");
    check([o many:1:2:3:4:5:6:7:8] == 87654321, "a block with many arguments");
    check(method_getNumberOfArguments(class_getInstanceMethod(c, @selector(add:and:))) == 4, "how many arguments");
    // The engine calls it as well.
    __block int asked = 0;
    class_addMethod(c, @selector(description), imp_implementationWithBlock(^id(id me) { asked++; return @"made"; }), "@@:");
    check([[NSString stringWithFormat:@"%@", o] isEqualToString:@"made"] && asked == 1, "a block the engine calls");
    IMP swapped = imp_implementationWithBlock(^id(id me) { return @"other"; });
    method_setImplementation(class_getInstanceMethod(c, @selector(description)), swapped);
    check([[NSString stringWithFormat:@"%@", o] isEqualToString:@"other"], "a method changed to a block");
    check(imp_getBlock(swapped) != 0 && imp_removeBlock(swapped) && !imp_removeBlock(swapped), "a block taken away");
    NSLog(@"runtime: %d wrong", wrong);
    exit(wrong != 0);
}
