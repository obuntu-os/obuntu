// ObuntuMetal — Real Universal (arm64 + x86_64) Metal GPU Application
// Loads external MSL shader from Contents/Resources/shaders.metal, compiles to SPIR-V on
// obuntu-mac-aot (or Apple Metal on real macOS), and draws live animated frames on CAMetalLayer.

#import <Cocoa/Cocoa.h>
#import <QuartzCore/QuartzCore.h>
#import <Metal/Metal.h>
#include <stdio.h>
#include <string.h>

#if defined(__arm64__) || defined(__aarch64__)
#define OBUNTU_METAL_ARCH "arm64"
#else
#define OBUNTU_METAL_ARCH "x86_64"
#endif

typedef struct FrameUniforms {
    float phase;
    float aspect;
    float pad0;
    float pad1;
} FrameUniforms;

static const char *FALLBACK_MSL =
    "#include <metal_stdlib>\n"
    "using namespace metal;\n"
    "struct FrameUniforms { float phase; float aspect; float pad0; float pad1; };\n"
    "struct VertexOut { float4 position [[position]]; float4 color; float2 uv; };\n"
    "vertex VertexOut vs_main(uint vid [[vertex_id]], constant FrameUniforms &u [[buffer(0)]]) {\n"
    "    VertexOut out;\n"
    "    constant float2 pts[3] = { float2(0.0, 0.78), float2(-0.78, -0.65), float2(0.78, -0.65) };\n"
    "    float c = cos(u.phase), s = sin(u.phase);\n"
    "    float2 p = pts[vid % 3];\n"
    "    float2 r = float2(p.x * c - p.y * s, p.x * s + p.y * c);\n"
    "    out.position = float4(r.x / u.aspect, r.y, 0.0, 1.0);\n"
    "    out.uv = r * 0.5 + 0.5;\n"
    "    out.color = float4(0.2 + 0.8 * (vid == 0), 0.3 + 0.7 * (vid == 1), 0.95, 1.0);\n"
    "    return out;\n"
    "}\n"
    "fragment float4 fs_main(VertexOut in [[stage_in]]) { return in.color; }\n";

@interface MetalAppDelegate : NSObject <NSApplicationDelegate> {
    NSWindow *_window;
    NSView *_metalView;
    CAMetalLayer *_metalLayer;
    id<MTLDevice> _device;
    id<MTLCommandQueue> _queue;
    id<MTLRenderPipelineState> _pipeline;
    id<MTLBuffer> _uniformBuffer;
    NSTimer *_timer;
    float _phase;
    NSUInteger _vertexCount;
    NSUInteger _frameCount;
}
- (void)renderFrame:(NSTimer *)timer;
@end

@implementation MetalAppDelegate

- (NSString *)loadShaderSource {
    NSBundle *bundle = [NSBundle mainBundle];
    NSString *path = [bundle pathForResource:@"shaders" ofType:@"metal"];
    if (path) {
        NSError *err = nil;
        NSString *src = [NSString stringWithContentsOfFile:path encoding:NSUTF8StringEncoding error:&err];
        if (src && [src length] > 0) {
            fprintf(stderr, "[ObuntuMetal] loaded bundled shaders.metal (%lu chars)\n", (unsigned long)[src length]);
            _vertexCount = 24;
            return src;
        }
    }
    fprintf(stderr, "[ObuntuMetal] using embedded MSL fallback\n");
    _vertexCount = 3;
    return [NSString stringWithUTF8String:FALLBACK_MSL];
}

- (void)applicationDidFinishLaunching:(NSNotification *)notification {
    (void)notification;
    _device = MTLCreateSystemDefaultDevice();
    if (!_device) {
        fprintf(stderr, "[ObuntuMetal] ERROR: MTLCreateSystemDefaultDevice() returned nil\n");
        [[NSApplication sharedApplication] terminate:nil];
        return;
    }

    _queue = [_device newCommandQueue];

    NSString *msl = [self loadShaderSource];
    NSError *err = nil;
    id<MTLLibrary> lib = [_device newLibraryWithSource:msl options:nil error:&err];
    if (!lib) {
        fprintf(stderr, "[ObuntuMetal] ERROR: MSL compilation failed\n");
        [[NSApplication sharedApplication] terminate:nil];
        return;
    }

    id<MTLFunction> vs = [lib newFunctionWithName:@"vs_main"];
    id<MTLFunction> fs = [lib newFunctionWithName:@"fs_main"];

    MTLRenderPipelineDescriptor *desc = [[MTLRenderPipelineDescriptor alloc] init];
    [desc setVertexFunction:vs];
    [desc setFragmentFunction:fs];
    [[[desc colorAttachments] objectAtIndexedSubscript:0] setPixelFormat:MTLPixelFormatBGRA8Unorm];

    _pipeline = [_device newRenderPipelineStateWithDescriptor:desc error:&err];
    [desc release];
    if (!_pipeline) {
        fprintf(stderr, "[ObuntuMetal] ERROR: pipeline creation failed\n");
        [[NSApplication sharedApplication] terminate:nil];
        return;
    }

    _uniformBuffer = [_device newBufferWithLength:sizeof(FrameUniforms) options:MTLResourceStorageModeShared];

    NSRect frame = NSMakeRect(0, 0, 640, 480);
    _window = [[NSWindow alloc] initWithContentRect:frame
                                          styleMask:(NSWindowStyleMaskTitled |
                                                     NSWindowStyleMaskClosable |
                                                     NSWindowStyleMaskResizable)
                                            backing:NSBackingStoreBuffered
                                              defer:NO];
    [_window setTitle:[NSString stringWithFormat:@"Obuntu Metal GPU (%s)", OBUNTU_METAL_ARCH]];
    [_window center];

    _metalView = [[NSView alloc] initWithFrame:frame];
    [_metalView setAutoresizingMask:(NSViewWidthSizable | NSViewHeightSizable)];
    [_metalView setWantsLayer:YES];

    _metalLayer = [[CAMetalLayer alloc] init];
    [_metalLayer setDevice:_device];
    [_metalLayer setPixelFormat:MTLPixelFormatBGRA8Unorm];
    [_metalLayer setFramebufferOnly:YES];
    [_metalLayer setOpaque:YES];
    [_metalLayer setFrame:frame];
    [_metalLayer setDrawableSize:CGSizeMake(640.0, 480.0)];
    [_metalView setLayer:_metalLayer];

    [_window setContentView:_metalView];
    [_window makeKeyAndOrderFront:nil];

    // Render initial frame immediately and animate via Foundation NSTimer
    [self renderFrame:nil];
    _timer = [NSTimer scheduledTimerWithTimeInterval:0.05
                                              target:self
                                            selector:@selector(renderFrame:)
                                            userInfo:nil
                                             repeats:YES];

    fprintf(stderr, "[ObuntuMetal] Metal GPU pipeline active on %s\n", OBUNTU_METAL_ARCH);
}

- (void)renderFrame:(NSTimer *)timer {
    (void)timer;
    if (!_metalLayer || !_pipeline || !_queue) {
        return;
    }

    _phase += 0.14f;
    _frameCount += 1;

    FrameUniforms u;
    u.phase = _phase;
    u.aspect = 640.0f / 480.0f;
    u.pad0 = 0.0f;
    u.pad1 = 0.0f;
    void *ptr = [_uniformBuffer contents];
    if (ptr) {
        memcpy(ptr, &u, sizeof(u));
    }

    id<CAMetalDrawable> drawable = [_metalLayer nextDrawable];
    if (!drawable) {
        return;
    }

    MTLRenderPassDescriptor *pass = [MTLRenderPassDescriptor renderPassDescriptor];
    MTLRenderPassColorAttachmentDescriptor *color0 = [[pass colorAttachments] objectAtIndexedSubscript:0];
    [color0 setTexture:[drawable texture]];
    [color0 setLoadAction:MTLLoadActionClear];
    [color0 setStoreAction:MTLStoreActionStore];
    [color0 setClearColor:MTLClearColorMake(0.05, 0.07, 0.14, 1.0)];

    id<MTLCommandBuffer> cmd = [_queue commandBuffer];
    id<MTLRenderCommandEncoder> enc = [cmd renderCommandEncoderWithDescriptor:pass];
    [enc setRenderPipelineState:_pipeline];
    [enc setVertexBuffer:_uniformBuffer offset:0 atIndex:0];
    [enc drawPrimitives:MTLPrimitiveTypeTriangle vertexStart:0 vertexCount:_vertexCount];
    [enc endEncoding];

    [cmd presentDrawable:drawable];
    [cmd commit];
    [cmd waitUntilCompleted];
}

- (BOOL)applicationShouldTerminateAfterLastWindowClosed:(NSApplication *)sender {
    (void)sender;
    return YES;
}

@end

int main(int argc, const char *argv[]) {
    (void)argc;
    (void)argv;
    NSAutoreleasePool *pool = [[NSAutoreleasePool alloc] init];
    NSApplication *app = [NSApplication sharedApplication];
    [app setActivationPolicy:NSApplicationActivationPolicyRegular];
    MetalAppDelegate *delegate = [[MetalAppDelegate alloc] init];
    [app setDelegate:delegate];
    [app run];
    [pool drain];
    return 0;
}
