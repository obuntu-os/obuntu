// Says what it "plays" and shows a notification, and hears the media keys; no window.
#import "appkit.h"

typedef struct dispatch_s *Queue;
extern void dispatch_after(unsigned long, Queue, void (^)(void));
extern unsigned long dispatch_time(unsigned long, long);
extern struct dispatch_s _dispatch_main_q;
extern void exit(int);

@interface MPRemoteCommandEvent : NSObject - (double)positionTime; - (NSString *)actionIdentifier; @end
@interface MPRemoteCommand : NSObject - (id)addTargetWithHandler:(NSInteger (^)(MPRemoteCommandEvent *))h; @end
@interface MPRemoteCommandCenter : NSObject + (MPRemoteCommandCenter *)sharedCommandCenter;
- (MPRemoteCommand *)nextTrackCommand; - (MPRemoteCommand *)pauseCommand; - (MPRemoteCommand *)playCommand; - (MPRemoteCommand *)changePlaybackPositionCommand; @end
@interface MPMediaItemArtwork : NSObject - (instancetype)initWithBoundsSize:(NSSize)s requestHandler:(NSImage *(^)(NSSize))h; @end
@interface MPNowPlayingInfoCenter : NSObject + (MPNowPlayingInfoCenter *)defaultCenter; - (void)setNowPlayingInfo:(id)d; - (void)setPlaybackState:(NSUInteger)s; @end
@interface UNMutableNotificationContent : NSObject - (void)setTitle:(NSString *)s; - (void)setBody:(NSString *)s; @end
@interface UNNotificationRequest : NSObject + (UNNotificationRequest *)requestWithIdentifier:(NSString *)i content:(id)c trigger:(id)t; @end
@interface UNUserNotificationCenter : NSObject + (UNUserNotificationCenter *)currentNotificationCenter;
- (void)requestAuthorizationWithOptions:(NSUInteger)o completionHandler:(void (^)(BOOL, id))h;
- (void)addNotificationRequest:(UNNotificationRequest *)r withCompletionHandler:(void (^)(id))h; - (void)removeAllDeliveredNotifications; @end
@interface NSImage (Drawn) + (NSImage *)imageWithSize:(NSSize)s flipped:(BOOL)f drawingHandler:(BOOL (^)(NSRect))h; @end

@interface NSObject (Delegates) - (void)setDelegate:(id)d; - (BOOL)isActive; @end
extern id NSApp;
@interface Hears : NSObject @end
@implementation Hears
- (void)userNotificationCenter:(id)c didReceiveNotificationResponse:(id)r withCompletionHandler:(void (^)(void))h { NSLog(@"playing: answered %@", [r actionIdentifier]); h(); }
- (void)applicationDidResignActive:(id)n { NSLog(@"playing: not in use"); }
- (void)applicationDidBecomeActive:(id)n { NSLog(@"playing: in use"); }
@end

void show_playing(void) {
    static NSWindow *window;
    window = [[NSWindow alloc] initWithContentRect:NSMakeRect(0, 0, 300, 200) styleMask:15 backing:2 defer:NO];
    [window setTitle:@"Playing"]; [window makeKeyAndOrderFront:0];
    [NSApp setDelegate:[Hears new]];
    MPRemoteCommandCenter *c = [MPRemoteCommandCenter sharedCommandCenter];
    [[c nextTrackCommand] addTargetWithHandler:^NSInteger(MPRemoteCommandEvent *e) { NSLog(@"playing: next"); return 0; }];
    [[c playCommand] addTargetWithHandler:^NSInteger(MPRemoteCommandEvent *e) { NSLog(@"playing: play"); return 0; }];
    [[c pauseCommand] addTargetWithHandler:^NSInteger(MPRemoteCommandEvent *e) { NSLog(@"playing: pause"); [[MPNowPlayingInfoCenter defaultCenter] setPlaybackState:2]; return 0; }];
    [[c changePlaybackPositionCommand] addTargetWithHandler:^NSInteger(MPRemoteCommandEvent *e) { NSLog(@"playing: at %.1f", [e positionTime]); return 0; }];
    id d = [NSMutableDictionary dictionary];
    [d setObject:@"A test tune" forKey:@"title"]; [d setObject:@"The Gallery" forKey:@"artist"]; [d setObject:[NSNumber numberWithDouble:180] forKey:@"playbackDuration"];
    [d setObject:[[MPMediaItemArtwork alloc] initWithBoundsSize:(NSSize){300, 300} requestHandler:^NSImage *(NSSize s) {
        return [NSImage imageWithSize:s flipped:NO drawingHandler:^BOOL(NSRect r) {
            [[NSColor colorWithHue:0.6 saturation:0.7 brightness:0.8 alpha:1] set]; [NSBezierPath fillRect:r];
            [[NSColor colorWithHue:0.1 saturation:0.8 brightness:1 alpha:1] set]; [NSBezierPath fillRect:NSMakeRect(0, 0, r.size.width / 2, r.size.height / 2)]; return YES; }]; }] forKey:@"artwork"];
    [[MPNowPlayingInfoCenter defaultCenter] setNowPlayingInfo:d];
    UNUserNotificationCenter *n = [UNUserNotificationCenter currentNotificationCenter];
    [(id)n setDelegate:[Hears new]];
    [n requestAuthorizationWithOptions:7 completionHandler:^(BOOL yes, id error) {
        NSLog(@"playing: allowed %d", yes);
        UNMutableNotificationContent *what = [UNMutableNotificationContent new];
        [what setTitle:@"Gallery"]; [what setBody:@"A test of notifications from a Mac app"];
        dispatch_after(dispatch_time(0, 3000000000), &_dispatch_main_q, ^{
        [n addNotificationRequest:[UNNotificationRequest requestWithIdentifier:@"test" content:what trigger:0] withCompletionHandler:^(id e) { NSLog(@"playing: added %@", e); }]; });
    }];
    dispatch_after(dispatch_time(0, 11000000000), &_dispatch_main_q, ^{ [n removeAllDeliveredNotifications]; });
    dispatch_after(dispatch_time(0, 12000000000), &_dispatch_main_q, ^{ [[MPNowPlayingInfoCenter defaultCenter] setNowPlayingInfo:0]; });
    dispatch_after(dispatch_time(0, 13000000000), &_dispatch_main_q, ^{ exit(0); });
}
