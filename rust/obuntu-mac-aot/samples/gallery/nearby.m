// Tells of services on the network and finds them again; no window. For a network of its own:
// bwrap --dev-bind / / --unshare-net ... Gallery nearby
#import "appkit.h"

@interface NSRunLoop : NSObject + (NSRunLoop *)currentRunLoop; - (BOOL)runMode:(NSString *)m beforeDate:(id)d; @end
@interface NSDate : NSObject + (id)dateWithTimeIntervalSinceNow:(double)s; @end
@interface NSObject (Same) - (BOOL)isEqual:(id)o; - (id)objectForKey:(id)k; - (unsigned long)length; - (unsigned long)count; @end
@interface NSNetService : NSObject
- (id)initWithDomain:(NSString *)d type:(NSString *)t name:(NSString *)n port:(int)p;
@property (assign) id delegate;
@property (readonly) NSString *name, *type, *hostName;
@property (readonly) long port;
@property (readonly) NSArray *addresses;
- (void)publish; - (void)stop; - (void)resolveWithTimeout:(double)s;
- (id)TXTRecordData; - (BOOL)setTXTRecordData:(id)d;
+ (id)dataFromTXTRecordDictionary:(id)d; + (id)dictionaryFromTXTRecordData:(id)d;
@end
@interface NSNetServiceBrowser : NSObject @property (assign) id delegate; - (void)searchForServicesOfType:(NSString *)t inDomain:(NSString *)d; - (void)stop; @end
typedef struct Ref *Ref;
extern int DNSServiceBrowse(Ref *, unsigned, unsigned, const char *, const char *, void (*)(Ref, unsigned, unsigned, int, const char *, const char *, const char *, void *), void *);
extern int DNSServiceResolve(Ref *, unsigned, unsigned, const char *, const char *, const char *, void (*)(Ref, unsigned, unsigned, int, const char *, const char *, unsigned short, unsigned short, const unsigned char *, void *), void *);
extern int DNSServiceProcessResult(Ref), DNSServiceRefSockFD(Ref);
extern void DNSServiceRefDeallocate(Ref);
extern const void *TXTRecordGetValuePtr(unsigned short, const void *, const char *, unsigned char *);
extern id nw_browse_descriptor_create_bonjour_service(const char *, const char *), nw_browser_create(id, id), nw_browse_result_copy_endpoint(id), nw_browse_result_copy_txt_record_object(id);
extern void nw_browse_descriptor_set_include_txt_record(id, BOOL), nw_browser_set_queue(id, id), nw_browser_start(id), nw_browser_cancel(id);
extern void nw_browser_set_browse_results_changed_handler(id, void (^)(id, id, BOOL)), nw_browser_set_state_changed_handler(id, void (^)(int, id));
extern unsigned long nw_browse_result_get_changes(id, id);
extern const char *nw_endpoint_get_bonjour_service_name(id);
extern BOOL nw_txt_record_access_key(id, const char *, BOOL (^)(const char *, int, const unsigned char *, unsigned long));
extern id nw_listener_create(id), nw_advertise_descriptor_create_bonjour_service(const char *, const char *, const char *);
extern void nw_listener_set_advertise_descriptor(id, id), nw_listener_set_queue(id, id), nw_listener_start(id), nw_listener_cancel(id), nw_listener_set_state_changed_handler(id, void (^)(int, id));
extern void nw_listener_set_new_connection_handler(id, void (^)(id));
extern unsigned short nw_listener_get_port(id);
extern struct dispatch_queue_s _dispatch_main_q;
extern int strcmp(const char *, const char *);
extern void exit(int);

typedef struct { long domain; int code; } Trouble;
typedef struct { long version; void *info, *retain, *release, *describe; } Context;
extern id CFNetServiceCreate(id, NSString *, NSString *, NSString *, int), CFNetServiceCreateCopy(id, id);
extern BOOL CFNetServiceSetClient(id, void (*)(id, Trouble *, void *), Context *), CFNetServiceRegisterWithOptions(id, unsigned long, Trouble *), CFNetServiceResolveWithTimeout(id, double, Trouble *);
extern void CFNetServiceScheduleWithRunLoop(id, void *, NSString *), CFNetServiceUnscheduleFromRunLoop(id, void *, NSString *), CFNetServiceCancel(id);
extern NSString *CFNetServiceGetName(id), *CFNetServiceGetType(id), *CFNetServiceGetTargetHost(id);
extern void *CFRunLoopGetMain(void);
extern id nw_parameters_create_secure_tcp(void (^)(id), void (^)(id));
extern void (^const _nw_parameters_configure_protocol_default_configuration)(id);
extern void (^const _nw_parameters_configure_protocol_disable)(id);
static void told(id s, Trouble *t, void *me) { if (!t->code) ++*(int *)me; }

static int wrong;
static void check(BOOL ok, const char *what) { if (!ok) { wrong++; NSLog(@"nearby: WRONG %s", what); } }
static void until(BOOL (^done)(void)) { for (int i = 0; i < 400 && !done(); i++) [[NSRunLoop currentRunLoop] runMode:@"kCFRunLoopDefaultMode" beforeDate:[NSDate dateWithTimeIntervalSinceNow:0.02]]; }

@interface Heard : NSObject { @public int published, resolved, gone; NSNetService *found; } @end
@implementation Heard
- (void)netServiceDidPublish:(NSNetService *)s { published++; }
- (void)netServiceBrowser:(id)b didFindService:(NSNetService *)s moreComing:(BOOL)m { found = [s retain]; }
- (void)netServiceBrowser:(id)b didRemoveService:(NSNetService *)s moreComing:(BOOL)m { if (s == found) gone++; }
- (void)netServiceDidResolveAddress:(NSNetService *)s { resolved++; }
@end
static void browsed(Ref r, unsigned flags, unsigned i, int e, const char *name, const char *kind, const char *domain, void *me) { if (!e && flags & 2 && !strcmp(name, "Lamp 1") && !strcmp(kind, "_lamp._tcp.") && !strcmp(domain, "local.")) ++*(int *)me; }
static void resolved(Ref r, unsigned flags, unsigned i, int e, const char *whole, const char *host, unsigned short port, unsigned short n, const unsigned char *text, void *me) {
    unsigned char size = 0;
    const char *v = TXTRecordGetValuePtr(n, text, "on", &size);
    if (!e && !strcmp(whole, "Lamp\\0321._lamp._tcp.local.") && port == (unsigned short)(1234 << 8 | 1234 >> 8) && size == 3 && v && v[0] == 'y') ++*(int *)me;
}

void check_nearby(void) {
    Heard *me = [Heard new];
    NSNetService *lamp = [[NSNetService alloc] initWithDomain:@"" type:@"_lamp._tcp." name:@"Lamp 1" port:1234];
    NSMutableDictionary *said = [NSMutableDictionary dictionary];
    [said setObject:@"yes" forKey:@"on"];
    check([lamp setTXTRecordData:[NSNetService dataFromTXTRecordDictionary:said]], "what a service says");
    lamp.delegate = me;
    [lamp publish];
    until(^BOOL { return me->published; });
    check(me->published == 1, "telling of a service");
    NSNetServiceBrowser *b = [NSNetServiceBrowser new];
    b.delegate = me;
    [b searchForServicesOfType:@"_lamp._tcp" inDomain:@"local."];
    until(^BOOL { return me->found != nil; });
    NSNetService *f = me->found;
    check([f.name isEqual:@"Lamp 1"] && [f.type isEqual:@"_lamp._tcp."] && f.port == -1, "finding it");
    f.delegate = me;
    [f resolveWithTimeout:5];
    until(^BOOL { return me->resolved; });
    id value = [[NSNetService dictionaryFromTXTRecordData:[f TXTRecordData]] objectForKey:@"on"];
    check(me->resolved == 1 && f.port == 1234 && [f.addresses count] && [f.hostName length] && [value length] == 3, "looking it up");

    Ref r = 0; int n = 0;
    check(!DNSServiceBrowse(&r, 0, 0, "_lamp._tcp", 0, browsed, &n) && DNSServiceRefSockFD(r) > 0 && !DNSServiceProcessResult(r) && n == 1, "finding it with functions");
    DNSServiceRefDeallocate(r);
    n = 0;
    check(!DNSServiceResolve(&r, 0, 0, "Lamp 1", "_lamp._tcp.", "local.", resolved, &n) && !DNSServiceProcessResult(r) && n == 1, "looking it up with functions");
    DNSServiceRefDeallocate(r);

    id q = (id)&_dispatch_main_q;
    __block int listens = 0, ended = 0, came = 0, texts = 0, left = 0;
    id l = nw_listener_create(nil), what = nw_browse_descriptor_create_bonjour_service("_seat._tcp", 0);
    nw_listener_set_advertise_descriptor(l, nw_advertise_descriptor_create_bonjour_service("Seat", "_seat._tcp", 0));
    nw_listener_set_queue(l, q);
    nw_listener_set_new_connection_handler(l, ^(id c) {});
    nw_listener_set_state_changed_handler(l, ^(int state, id e) { if (state == 2) listens = nw_listener_get_port(l); if (state == 4) ended++; });
    nw_listener_start(l);
    nw_browse_descriptor_set_include_txt_record(what, YES);
    id w = nw_browser_create(what, nil), lamps = nw_browser_create(({ id d = nw_browse_descriptor_create_bonjour_service("_lamp._tcp", 0); nw_browse_descriptor_set_include_txt_record(d, YES); d; }), nil);
    nw_browser_set_queue(w, q); nw_browser_set_queue(lamps, q);
    nw_browser_set_state_changed_handler(w, ^(int state, id e) { if (state == 3) ended++; });
    nw_browser_set_browse_results_changed_handler(w, ^(id old, id new, BOOL last) {
        unsigned long c = nw_browse_result_get_changes(old, new);
        if (c == 2 && !strcmp(nw_endpoint_get_bonjour_service_name(nw_browse_result_copy_endpoint(new)), "Seat")) came++;
        if (c == 4) left++;
    });
    nw_browser_set_browse_results_changed_handler(lamps, ^(id old, id new, BOOL last) {
        if (new) nw_txt_record_access_key(nw_browse_result_copy_txt_record_object(new), "on", ^BOOL(const char *k, int how, const unsigned char *v, unsigned long n) { if (how == 4 && n == 3 && v[0] == 'y') texts++; return YES; });
    });
    nw_browser_start(w); nw_browser_start(lamps);
    until(^BOOL { return listens && came && texts; });
    check(listens > 0 && came == 1 && texts == 1, "Network's own way");
    nw_listener_cancel(l);
    until(^BOOL { return left && ended; });
    nw_browser_cancel(w); nw_browser_cancel(lamps);
    until(^BOOL { return ended == 2; });
    check(left == 1 && ended == 2, "one that leaves");
    Trouble t = { 1, 1 }; int done = 0;
    id bell = CFNetServiceCreate(nil, @"", @"_bell._tcp", @"Bell", 99), other = CFNetServiceCreateCopy(nil, bell);
    CFNetServiceSetClient(bell, told, &(Context){ 0, &done, 0, 0, 0 });
    CFNetServiceScheduleWithRunLoop(bell, CFRunLoopGetMain(), @"kCFRunLoopCommonModes");
    check(CFNetServiceRegisterWithOptions(bell, 0, &t) && !t.code, "a service of Core Foundation");
    until(^BOOL { return done; });
    check(done == 1 && [CFNetServiceGetName(bell) isEqual:@"Bell"] && [CFNetServiceGetType(bell) isEqual:@"_bell._tcp."], "being told it is there");
    check(CFNetServiceResolveWithTimeout(other, 5, &t) && [CFNetServiceGetTargetHost(other) length], "waiting for one");
    CFNetServiceUnscheduleFromRunLoop(bell, CFRunLoopGetMain(), @"kCFRunLoopCommonModes");
    CFNetServiceCancel(bell);
    CFNetServiceCancel(other);
    id nobody = CFNetServiceCreate(nil, @"", @"_bell._tcp", @"Nobody", 0);
    check(!CFNetServiceResolveWithTimeout(nobody, 0.3, &t) && t.code == -72007, "one that is not there");
    __block int refused = 0;
    id secret = nw_listener_create(nw_parameters_create_secure_tcp(_nw_parameters_configure_protocol_default_configuration, _nw_parameters_configure_protocol_default_configuration));
    nw_listener_set_queue(secret, q);
    nw_listener_set_state_changed_handler(secret, ^(int state, id e) { refused = state; });
    nw_listener_start(secret);
    until(^BOOL { return refused; });
    check(refused == 3, "never listening in the open instead");
    id plain = nw_listener_create(nw_parameters_create_secure_tcp(_nw_parameters_configure_protocol_disable, _nw_parameters_configure_protocol_default_configuration));
    nw_listener_set_queue(plain, q);
    refused = 0;
    nw_listener_set_state_changed_handler(plain, ^(int state, id e) { refused = state; });
    nw_listener_start(plain);
    until(^BOOL { return refused; });
    check(refused == 2, "listening without encryption where the app says so");
    nw_listener_cancel(plain);
    [lamp stop];
    until(^BOOL { return me->gone; });
    check(me->gone == 1, "the service that is gone");
    [b stop];
    NSLog(@"nearby: %d wrong", wrong);
    exit(wrong != 0);
}
