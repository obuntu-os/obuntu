//! Clean-room, spec-accurate C11/POSIX/Darwin, Objective-C, Dispatch, CoreFoundation,
//! Foundation, CoreGraphics, CoreText, QuartzCore, AppKit, Cocoa, Metal, MetalKit,
//! Audio/Media, Security, and WebKit headers + Clang `module.modulemap` and Swift `.swiftinterface` stubs.
//!
//! Zero proprietary Apple SDK text; authored strictly from public POSIX/C/ObjC/Apple API specifications
//! to match `obuntu-mac-aot` and macOS 14 ABI layouts byte-for-byte.

use std::collections::HashSet;
use std::fs;
use std::path::Path;

/// Return the static slice of all clean-room header, modulemap, and `.swiftinterface` entries.
pub fn all_header_entries() -> &'static [(&'static str, &'static str)] {
    ALL_HEADERS
}

/// Fast fingerprint bytes for header contents (used in `.obuntu-sdk-stamp`).
pub fn headers_fingerprint_bytes() -> [u8; 32] {
    let mut buf = Vec::with_capacity(ALL_HEADERS.len() * 32);
    for &(rel, body) in ALL_HEADERS {
        buf.extend_from_slice(rel.as_bytes());
        buf.push(0);
        buf.extend_from_slice(&(body.len() as u64).to_le_bytes());
        let h = crate::sha256::sha256(body.as_bytes());
        buf.extend_from_slice(&h[..8]);
    }
    crate::sha256::sha256(&buf)
}

/// Emit all clean-room headers, modulemaps, and `.swiftinterface` files into `sdk_root` in parallel.
pub fn emit_all_headers(sdk_root: &Path) -> Result<usize, String> {
    // Pre-create all unique parent directories once on the main thread (eliminates 81 redundant mkdir syscalls)
    let mut dirs = HashSet::new();
    for &(rel, _) in ALL_HEADERS {
        if let Some(p) = Path::new(rel).parent() {
            if !p.as_os_str().is_empty() && dirs.insert(p) {
                fs::create_dir_all(sdk_root.join(p))
                    .map_err(|e| format!("failed to create header dir {}: {e}", p.display()))?;
            }
        }
    }

    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min(8);
    let chunk_sz = ALL_HEADERS.len().div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        let handles: Vec<_> = ALL_HEADERS
            .chunks(chunk_sz)
            .map(|batch| {
                scope.spawn(move || -> Result<(), String> {
                    for &(rel, body) in batch {
                        let full = sdk_root.join(rel);
                        if let Ok(existing) = fs::read(&full) {
                            if existing == body.as_bytes() {
                                continue;
                            }
                        }
                        fs::write(&full, body)
                            .map_err(|e| format!("failed to write header {}: {e}", full.display()))?;
                    }
                    Ok(())
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap()?;
        }
        Ok::<(), String>(())
    })?;

    Ok(ALL_HEADERS.len())
}

const ALL_HEADERS: &[(&str, &str)] = &[
        // --- Core C / POSIX / Darwin headers under usr/include/ ---
        ("usr/include/TargetConditionals.h", HDR_TARGET_CONDITIONALS),
        ("usr/include/Availability.h", HDR_AVAILABILITY),
        ("usr/include/AvailabilityMacros.h", HDR_AVAILABILITY_MACROS),
        ("usr/include/stdint.h", HDR_STDINT),
        ("usr/include/inttypes.h", HDR_INTTYPES),
        ("usr/include/limits.h", HDR_LIMITS),
        ("usr/include/assert.h", HDR_ASSERT),
        ("usr/include/ctype.h", HDR_CTYPE),
        ("usr/include/errno.h", HDR_ERRNO),
        ("usr/include/math.h", HDR_MATH),
        ("usr/include/stdio.h", HDR_STDIO),
        ("usr/include/stdlib.h", HDR_STDLIB),
        ("usr/include/string.h", HDR_STRING),
        ("usr/include/strings.h", HDR_STRINGS),
        ("usr/include/time.h", HDR_TIME),
        ("usr/include/unistd.h", HDR_UNISTD),
        ("usr/include/fcntl.h", HDR_FCNTL),
        ("usr/include/signal.h", HDR_SIGNAL),
        ("usr/include/pthread.h", HDR_PTHREAD),
        ("usr/include/dlfcn.h", HDR_DLFCN),
        ("usr/include/Block.h", HDR_BLOCK),
        ("usr/include/sys/types.h", HDR_SYS_TYPES),
        ("usr/include/sys/stat.h", HDR_SYS_STAT),
        ("usr/include/sys/time.h", HDR_SYS_TIME),
        ("usr/include/sys/sysctl.h", HDR_SYS_SYSCTL),
        ("usr/include/sys/mman.h", HDR_SYS_MMAN),
        ("usr/include/sys/socket.h", HDR_SYS_SOCKET),
        ("usr/include/netinet/in.h", HDR_NETINET_IN),
        ("usr/include/arpa/inet.h", HDR_ARPA_INET),
        ("usr/include/mach/mach_time.h", HDR_MACH_TIME),
        ("usr/include/mach-o/dyld.h", HDR_MACHO_DYLD),
        ("usr/include/os/lock.h", HDR_OS_LOCK),
        ("usr/include/objc/objc.h", HDR_OBJC_OBJC),
        ("usr/include/objc/runtime.h", HDR_OBJC_RUNTIME),
        ("usr/include/objc/message.h", HDR_OBJC_MESSAGE),
        ("usr/include/objc/NSObject.h", HDR_OBJC_NSOBJECT),
        ("usr/include/dispatch/dispatch.h", HDR_DISPATCH),
        ("usr/include/module.modulemap", MODULEMAP_USR),
        // Clean-room C++17 standard headers under usr/include/c++/v1/
        ("usr/include/c++/v1/cstdint", HDR_CXX_CSTDINT),
        ("usr/include/c++/v1/cstddef", HDR_CXX_CSTDDEF),
        ("usr/include/c++/v1/cmath", HDR_CXX_CMATH),
        ("usr/include/c++/v1/cstdio", HDR_CXX_CSTDIO),
        ("usr/include/c++/v1/cstdlib", HDR_CXX_CSTDLIB),
        ("usr/include/c++/v1/cstring", HDR_CXX_CSTRING),
        ("usr/include/c++/v1/new", HDR_CXX_NEW),
        ("usr/include/c++/v1/utility", HDR_CXX_UTILITY),
        ("usr/include/c++/v1/type_traits", HDR_CXX_TYPE_TRAITS),
        ("usr/include/c++/v1/algorithm", HDR_CXX_ALGORITHM),
        ("usr/include/c++/v1/array", HDR_CXX_ARRAY),
        ("usr/include/c++/v1/vector", HDR_CXX_VECTOR),
        ("usr/include/c++/v1/string", HDR_CXX_STRING),
        // --- Framework headers, modulemaps, and clean-room .swiftinterface stubs ---
        (
            "System/Library/Frameworks/CoreFoundation.framework/Headers/CoreFoundation.h",
            HDR_COREFOUNDATION,
        ),
        (
            "System/Library/Frameworks/CoreFoundation.framework/Modules/module.modulemap",
            "framework module CoreFoundation [system] {\n  umbrella header \"CoreFoundation.h\"\n  export *\n}\n",
        ),
        (
            "System/Library/Frameworks/Foundation.framework/Headers/Foundation.h",
            HDR_FOUNDATION,
        ),
        (
            "System/Library/Frameworks/Foundation.framework/Modules/module.modulemap",
            "framework module Foundation [system] {\n  umbrella header \"Foundation.h\"\n  export *\n}\n",
        ),
        (
            "System/Library/Frameworks/Foundation.framework/Modules/Foundation.swiftmodule/arm64-apple-macos.swiftinterface",
            SWIFTINTERFACE_FOUNDATION_ARM64,
        ),
        (
            "System/Library/Frameworks/Foundation.framework/Modules/Foundation.swiftmodule/x86_64-apple-macos.swiftinterface",
            SWIFTINTERFACE_FOUNDATION_X64,
        ),
        (
            "System/Library/Frameworks/CoreGraphics.framework/Headers/CoreGraphics.h",
            HDR_COREGRAPHICS,
        ),
        (
            "System/Library/Frameworks/CoreGraphics.framework/Modules/module.modulemap",
            "framework module CoreGraphics [system] {\n  umbrella header \"CoreGraphics.h\"\n  export *\n}\n",
        ),
        (
            "System/Library/Frameworks/CoreText.framework/Headers/CoreText.h",
            HDR_CORETEXT,
        ),
        (
            "System/Library/Frameworks/CoreText.framework/Modules/module.modulemap",
            "framework module CoreText [system] {\n  umbrella header \"CoreText.h\"\n  export *\n}\n",
        ),
        (
            "System/Library/Frameworks/QuartzCore.framework/Headers/QuartzCore.h",
            HDR_QUARTZCORE,
        ),
        (
            "System/Library/Frameworks/QuartzCore.framework/Modules/module.modulemap",
            "framework module QuartzCore [system] {\n  umbrella header \"QuartzCore.h\"\n  export *\n}\n",
        ),
        (
            "System/Library/Frameworks/AppKit.framework/Headers/AppKit.h",
            HDR_APPKIT,
        ),
        (
            "System/Library/Frameworks/AppKit.framework/Modules/module.modulemap",
            "framework module AppKit [system] {\n  umbrella header \"AppKit.h\"\n  export *\n}\n",
        ),
        (
            "System/Library/Frameworks/AppKit.framework/Modules/AppKit.swiftmodule/arm64-apple-macos.swiftinterface",
            SWIFTINTERFACE_APPKIT_ARM64,
        ),
        (
            "System/Library/Frameworks/AppKit.framework/Modules/AppKit.swiftmodule/x86_64-apple-macos.swiftinterface",
            SWIFTINTERFACE_APPKIT_X64,
        ),
        (
            "System/Library/Frameworks/Cocoa.framework/Headers/Cocoa.h",
            HDR_COCOA,
        ),
        (
            "System/Library/Frameworks/Cocoa.framework/Modules/module.modulemap",
            "framework module Cocoa [system] {\n  umbrella header \"Cocoa.h\"\n  export *\n}\n",
        ),
        (
            "System/Library/Frameworks/Metal.framework/Headers/Metal.h",
            HDR_METAL,
        ),
        (
            "System/Library/Frameworks/Metal.framework/Modules/module.modulemap",
            "framework module Metal [system] {\n  umbrella header \"Metal.h\"\n  export *\n}\n",
        ),
        (
            "System/Library/Frameworks/Metal.framework/Modules/Metal.swiftmodule/arm64-apple-macos.swiftinterface",
            SWIFTINTERFACE_METAL_ARM64,
        ),
        (
            "System/Library/Frameworks/Metal.framework/Modules/Metal.swiftmodule/x86_64-apple-macos.swiftinterface",
            SWIFTINTERFACE_METAL_X64,
        ),
        (
            "System/Library/Frameworks/MetalKit.framework/Headers/MetalKit.h",
            HDR_METALKIT,
        ),
        (
            "System/Library/Frameworks/MetalKit.framework/Modules/module.modulemap",
            "framework module MetalKit [system] {\n  umbrella header \"MetalKit.h\"\n  export *\n}\n",
        ),
        (
            "System/Library/Frameworks/Security.framework/Headers/Security.h",
            HDR_SECURITY,
        ),
        (
            "System/Library/Frameworks/Security.framework/Modules/module.modulemap",
            "framework module Security [system] {\n  umbrella header \"Security.h\"\n  export *\n}\n",
        ),
        (
            "System/Library/Frameworks/CoreAudio.framework/Headers/CoreAudio.h",
            HDR_COREAUDIO,
        ),
        (
            "System/Library/Frameworks/AudioToolbox.framework/Headers/AudioToolbox.h",
            HDR_AUDIOTOOLBOX,
        ),
        (
            "System/Library/Frameworks/AVFoundation.framework/Headers/AVFoundation.h",
            HDR_AVFOUNDATION,
        ),
        (
            "System/Library/Frameworks/WebKit.framework/Headers/WebKit.h",
            HDR_WEBKIT,
        ),
        (
            "System/Library/Frameworks/ImageIO.framework/Headers/ImageIO.h",
            HDR_IMAGEIO,
        ),
        (
            "System/Library/Frameworks/ImageIO.framework/Modules/module.modulemap",
            "framework module ImageIO [system] {\n  umbrella header \"ImageIO.h\"\n  export *\n}\n",
        ),
        (
            "System/Library/Frameworks/CoreVideo.framework/Headers/CoreVideo.h",
            HDR_COREVIDEO,
        ),
        (
            "System/Library/Frameworks/CoreVideo.framework/Modules/module.modulemap",
            "framework module CoreVideo [system] {\n  umbrella header \"CoreVideo.h\"\n  export *\n}\n",
        ),
        (
            "System/Library/Frameworks/CoreMedia.framework/Headers/CoreMedia.h",
            HDR_COREMEDIA,
        ),
        (
            "System/Library/Frameworks/CoreMedia.framework/Modules/module.modulemap",
            "framework module CoreMedia [system] {\n  umbrella header \"CoreMedia.h\"\n  export *\n}\n",
        ),
        (
            "System/Library/Frameworks/Accelerate.framework/Headers/Accelerate.h",
            HDR_ACCELERATE,
        ),
        (
            "System/Library/Frameworks/Accelerate.framework/Modules/module.modulemap",
            "framework module Accelerate [system] {\n  umbrella header \"Accelerate.h\"\n  export *\n}\n",
        ),
];

const HDR_TARGET_CONDITIONALS: &str = r#"#ifndef _OBUNTU_TARGET_CONDITIONALS_H
#define _OBUNTU_TARGET_CONDITIONALS_H

#define TARGET_OS_MAC               1
#define TARGET_OS_OSX               1
#define TARGET_OS_IPHONE            0
#define TARGET_OS_IOS               0
#define TARGET_OS_SIMULATOR         0
#define TARGET_OS_UNIX              1
#define TARGET_OS_WIN32             0
#define TARGET_OS_LINUX             0

#if defined(__aarch64__) || defined(__arm64__)
#define TARGET_CPU_ARM64            1
#define TARGET_CPU_X86_64           0
#define TARGET_RT_64_BIT            1
#define TARGET_RT_LITTLE_ENDIAN     1
#elif defined(__x86_64__)
#define TARGET_CPU_ARM64            0
#define TARGET_CPU_X86_64           1
#define TARGET_RT_64_BIT            1
#define TARGET_RT_LITTLE_ENDIAN     1
#endif

#endif
"#;

const HDR_AVAILABILITY: &str = r#"#ifndef _OBUNTU_AVAILABILITY_H
#define _OBUNTU_AVAILABILITY_H
#define __MAC_10_15 101500
#define __MAC_11_0  110000
#define __MAC_12_0  120000
#define __MAC_13_0  130000
#define __MAC_14_0  140000
#define API_AVAILABLE(...)
#define API_DEPRECATED(...)
#define API_UNAVAILABLE(...)
#define __OSX_AVAILABLE_STARTING(_mac, _iphone)
#endif
"#;

const HDR_AVAILABILITY_MACROS: &str = r#"#ifndef _OBUNTU_AVAILABILITY_MACROS_H
#define _OBUNTU_AVAILABILITY_MACROS_H
#include <Availability.h>
#define AVAILABLE_MAC_OS_X_VERSION_10_15_AND_LATER
#define DEPRECATED_IN_MAC_OS_X_VERSION_10_15_AND_LATER
#endif
"#;

const HDR_STDINT: &str = r#"#ifndef _OBUNTU_STDINT_H
#define _OBUNTU_STDINT_H

typedef signed char        int8_t;
typedef short              int16_t;
typedef int                int32_t;
typedef long long          int64_t;
typedef unsigned char      uint8_t;
typedef unsigned short     uint16_t;
typedef unsigned int       uint32_t;
typedef unsigned long long uint64_t;

typedef int8_t   int_least8_t;
typedef int16_t  int_least16_t;
typedef int32_t  int_least32_t;
typedef int64_t  int_least64_t;
typedef uint8_t  uint_least8_t;
typedef uint16_t uint_least16_t;
typedef uint32_t uint_least32_t;
typedef uint64_t uint_least64_t;

typedef int8_t   int_fast8_t;
typedef int16_t  int_fast16_t;
typedef int32_t  int_fast32_t;
typedef int64_t  int_fast64_t;
typedef uint8_t  uint_fast8_t;
typedef uint16_t uint_fast16_t;
typedef uint32_t uint_fast32_t;
typedef uint64_t uint_fast64_t;

typedef long          intptr_t;
typedef unsigned long uintptr_t;
typedef long          intmax_t;
typedef unsigned long uintmax_t;

#define INT8_MIN   (-128)
#define INT8_MAX   127
#define UINT8_MAX  255U
#define INT16_MIN  (-32768)
#define INT16_MAX  32767
#define UINT16_MAX 65535U
#define INT32_MIN  (-2147483647 - 1)
#define INT32_MAX  2147483647
#define UINT32_MAX 4294967295U
#define INT64_MIN  (-9223372036854775807LL - 1)
#define INT64_MAX  9223372036854775807LL
#define UINT64_MAX 18446744073709551615ULL
#define SIZE_MAX   UINT64_MAX
#define INTPTR_MIN INT64_MIN
#define INTPTR_MAX INT64_MAX
#define UINTPTR_MAX UINT64_MAX

#define INT8_C(c)   c
#define INT16_C(c)  c
#define INT32_C(c)  c
#define INT64_C(c)  c ## LL
#define UINT8_C(c)  c ## U
#define UINT16_C(c) c ## U
#define UINT32_C(c) c ## U
#define UINT64_C(c) c ## ULL

#endif
"#;

const HDR_INTTYPES: &str = r#"#ifndef _OBUNTU_INTTYPES_H
#define _OBUNTU_INTTYPES_H
#include <stdint.h>
#define PRId8  "d"
#define PRId16 "d"
#define PRId32 "d"
#define PRId64 "lld"
#define PRIu8  "u"
#define PRIu16 "u"
#define PRIu32 "u"
#define PRIu64 "llu"
#define PRIx32 "x"
#define PRIx64 "llx"
#define PRIX64 "llX"
#endif
"#;

const HDR_LIMITS: &str = r#"#ifndef _OBUNTU_LIMITS_H
#define _OBUNTU_LIMITS_H
#define CHAR_BIT   8
#define SCHAR_MIN  (-128)
#define SCHAR_MAX  127
#define UCHAR_MAX  255
#define CHAR_MIN   SCHAR_MIN
#define CHAR_MAX   SCHAR_MAX
#define SHRT_MIN   (-32768)
#define SHRT_MAX   32767
#define USHRT_MAX  65535
#define INT_MIN    (-2147483647 - 1)
#define INT_MAX    2147483647
#define UINT_MAX   4294967295U
#define LONG_MIN   (-9223372036854775807L - 1L)
#define LONG_MAX   9223372036854775807L
#define ULONG_MAX  18446744073709551615UL
#define LLONG_MIN  (-9223372036854775807LL - 1LL)
#define LLONG_MAX  9223372036854775807LL
#define ULLONG_MAX 18446744073709551615ULL
#define PATH_MAX   1024
#endif
"#;

const HDR_ASSERT: &str = r#"#ifndef _OBUNTU_ASSERT_H
#define _OBUNTU_ASSERT_H
#ifdef __cplusplus
extern "C" {
#endif
void __assert_rtn(const char *func, const char *file, int line, const char *expr) __attribute__((noreturn));
#ifdef __cplusplus
}
#endif
#ifdef NDEBUG
#define assert(e) ((void)0)
#else
#define assert(e) ((void)((e) ? 0 : (__assert_rtn(__func__, __FILE__, __LINE__, #e), 0)))
#endif
#endif
"#;

const HDR_CTYPE: &str = r#"#ifndef _OBUNTU_CTYPE_H
#define _OBUNTU_CTYPE_H
#ifdef __cplusplus
extern "C" {
#endif
int isalnum(int c);
int isalpha(int c);
int iscntrl(int c);
int isdigit(int c);
int isgraph(int c);
int islower(int c);
int isprint(int c);
int ispunct(int c);
int isspace(int c);
int isupper(int c);
int isxdigit(int c);
int tolower(int c);
int toupper(int c);
#ifdef __cplusplus
}
#endif
#endif
"#;

const HDR_ERRNO: &str = r#"#ifndef _OBUNTU_ERRNO_H
#define _OBUNTU_ERRNO_H
#ifdef __cplusplus
extern "C" {
#endif
extern int *__error(void);
#define errno (*__error())
#ifdef __cplusplus
}
#endif
#define EPERM   1
#define ENOENT  2
#define ESRCH   3
#define EINTR   4
#define EIO     5
#define EBADF   9
#define ECHILD  10
#define ENOMEM  12
#define EACCES  13
#define EFAULT  14
#define EBUSY   16
#define EEXIST  17
#define ENOTDIR 20
#define EISDIR  21
#define EINVAL  22
#define EMFILE  24
#define ENOSPC  28
#define EPIPE   32
#define ERANGE  34
#define EAGAIN  35
#define EWOULDBLOCK EAGAIN
#define EINPROGRESS 36
#define ETIMEDOUT 60
#define ECONNREFUSED 61
#define ENOSYS  78
#endif
"#;

const HDR_MATH: &str = r#"#ifndef _OBUNTU_MATH_H
#define _OBUNTU_MATH_H
#ifdef __cplusplus
extern "C" {
#endif
#define M_E        2.71828182845904523536
#define M_PI       3.14159265358979323846
#define M_PI_2     1.57079632679489661923
#define M_PI_4     0.78539816339744830962
#define M_SQRT2    1.41421356237309504880
#define HUGE_VAL   __builtin_huge_val()
#define INFINITY   __builtin_inff()
#define NAN        __builtin_nanf("")
#define isnan(x)   __builtin_isnan(x)
#define isinf(x)   __builtin_isinf(x)
#define isfinite(x) __builtin_isfinite(x)

double sin(double x);
double cos(double x);
double tan(double x);
double asin(double x);
double acos(double x);
double atan(double x);
double atan2(double y, double x);
double sinh(double x);
double cosh(double x);
double tanh(double x);
double exp(double x);
double exp2(double x);
double log(double x);
double log2(double x);
double log10(double x);
double pow(double x, double y);
double sqrt(double x);
double cbrt(double x);
double hypot(double x, double y);
double ceil(double x);
double floor(double x);
double round(double x);
double trunc(double x);
double fabs(double x);
double fmod(double x, double y);
double fmin(double x, double y);
double fmax(double x, double y);
double copysign(double x, double y);

float sinf(float x);
float cosf(float x);
float tanf(float x);
float asinf(float x);
float acosf(float x);
float atanf(float x);
float atan2f(float y, float x);
float expf(float x);
float logf(float x);
float powf(float x, float y);
float sqrtf(float x);
float ceilf(float x);
float floorf(float x);
float roundf(float x);
float truncf(float x);
float fabsf(float x);
float fmodf(float x, float y);
float fminf(float x, float y);
float fmaxf(float x, float y);
#ifdef __cplusplus
}
#endif
#endif
"#;

const HDR_STDIO: &str = r#"#ifndef _OBUNTU_STDIO_H
#define _OBUNTU_STDIO_H
#include <stdarg.h>
#include <stddef.h>
#include <sys/types.h>
#ifdef __cplusplus
extern "C" {
#endif

typedef struct __sFILE FILE;
extern FILE *__stdinp;
extern FILE *__stdoutp;
extern FILE *__stderrp;
#define stdin  __stdinp
#define stdout __stdoutp
#define stderr __stderrp

#define EOF      (-1)
#define SEEK_SET 0
#define SEEK_CUR 1
#define SEEK_END 2
#define BUFSIZ   1024

int printf(const char *fmt, ...);
int fprintf(FILE *stream, const char *fmt, ...);
int sprintf(char *buf, const char *fmt, ...);
int snprintf(char *buf, size_t size, const char *fmt, ...);
int vprintf(const char *fmt, va_list ap);
int vfprintf(FILE *stream, const char *fmt, va_list ap);
int vsnprintf(char *buf, size_t size, const char *fmt, va_list ap);
int sscanf(const char *str, const char *fmt, ...);
int puts(const char *s);
int fputs(const char *s, FILE *stream);
int putchar(int c);
int fputc(int c, FILE *stream);
int fgetc(FILE *stream);
char *fgets(char *s, int n, FILE *stream);
FILE *fopen(const char *path, const char *mode);
FILE *fdopen(int fd, const char *mode);
int fclose(FILE *stream);
size_t fread(void *ptr, size_t size, size_t nmemb, FILE *stream);
size_t fwrite(const void *ptr, size_t size, size_t nmemb, FILE *stream);
int fseek(FILE *stream, long offset, int whence);
long ftell(FILE *stream);
void rewind(FILE *stream);
int fflush(FILE *stream);
int feof(FILE *stream);
int ferror(FILE *stream);
int fileno(FILE *stream);
int remove(const char *path);
int rename(const char *oldpath, const char *newpath);
void perror(const char *s);

#ifdef __cplusplus
}
#endif
#endif
"#;

const HDR_STDLIB: &str = r#"#ifndef _OBUNTU_STDLIB_H
#define _OBUNTU_STDLIB_H
#include <stddef.h>
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif

#define EXIT_SUCCESS 0
#define EXIT_FAILURE 1

void *malloc(size_t size);
void *calloc(size_t nmemb, size_t size);
void *realloc(void *ptr, size_t size);
void free(void *ptr);
int posix_memalign(void **memptr, size_t alignment, size_t size);
void *aligned_alloc(size_t alignment, size_t size);

void abort(void) __attribute__((noreturn));
void exit(int status) __attribute__((noreturn));
void _Exit(int status) __attribute__((noreturn));
int atexit(void (*func)(void));

char *getenv(const char *name);
int setenv(const char *name, const char *value, int overwrite);
int unsetenv(const char *name);

int atoi(const char *s);
long atol(const char *s);
long long atoll(const char *s);
double atof(const char *s);
long strtol(const char *nptr, char **endptr, int base);
unsigned long strtoul(const char *nptr, char **endptr, int base);
long long strtoll(const char *nptr, char **endptr, int base);
unsigned long long strtoull(const char *nptr, char **endptr, int base);
double strtod(const char *nptr, char **endptr);
float strtof(const char *nptr, char **endptr);

int abs(int j);
long labs(long j);
long long llabs(long long j);

void qsort(void *base, size_t nmemb, size_t size, int (*compar)(const void *, const void *));
void *bsearch(const void *key, const void *base, size_t nmemb, size_t size, int (*compar)(const void *, const void *));
uint32_t arc4random(void);
uint32_t arc4random_uniform(uint32_t upper_bound);
void arc4random_buf(void *buf, size_t nbytes);
char *realpath(const char *path, char *resolved_path);

#ifdef __cplusplus
}
#endif
#endif
"#;

const HDR_STRING: &str = r#"#ifndef _OBUNTU_STRING_H
#define _OBUNTU_STRING_H
#include <stddef.h>
#ifdef __cplusplus
extern "C" {
#endif

void *memcpy(void *dst, const void *src, size_t n);
void *memmove(void *dst, const void *src, size_t n);
void *memset(void *b, int c, size_t len);
int memcmp(const void *s1, const void *s2, size_t n);
void *memchr(const void *s, int c, size_t n);

size_t strlen(const char *s);
size_t strnlen(const char *s, size_t maxlen);
char *strcpy(char *dst, const char *src);
char *strncpy(char *dst, const char *src, size_t len);
size_t strlcpy(char *dst, const char *src, size_t dstsize);
char *strcat(char *s1, const char *s2);
char *strncat(char *s1, const char *s2, size_t n);
int strcmp(const char *s1, const char *s2);
int strncmp(const char *s1, const char *s2, size_t n);
char *strchr(const char *s, int c);
char *strrchr(const char *s, int c);
char *strstr(const char *haystack, const char *needle);
char *strdup(const char *s1);
char *strndup(const char *s1, size_t n);
char *strerror(int errnum);

#ifdef __cplusplus
}
#endif
#endif
"#;

const HDR_STRINGS: &str = r#"#ifndef _OBUNTU_STRINGS_H
#define _OBUNTU_STRINGS_H
#include <stddef.h>
#ifdef __cplusplus
extern "C" {
#endif
int strcasecmp(const char *s1, const char *s2);
int strncasecmp(const char *s1, const char *s2, size_t n);
void bzero(void *s, size_t n);
#ifdef __cplusplus
}
#endif
#endif
"#;

const HDR_TIME: &str = r#"#ifndef _OBUNTU_TIME_H
#define _OBUNTU_TIME_H
#include <stddef.h>
#include <sys/types.h>
#ifdef __cplusplus
extern "C" {
#endif

typedef long time_t;
typedef unsigned long clock_t;
typedef int clockid_t;

#define CLOCK_REALTIME           0
#define CLOCK_MONOTONIC          6
#define CLOCK_MONOTONIC_RAW      4
#define CLOCK_UPTIME_RAW         8

struct timespec {
    time_t tv_sec;
    long   tv_nsec;
};

struct tm {
    int tm_sec, tm_min, tm_hour, tm_mday, tm_mon, tm_year, tm_wday, tm_yday, tm_isdst;
    long tm_gmtoff;
    char *tm_zone;
};

time_t time(time_t *tloc);
int clock_gettime(clockid_t clock_id, struct timespec *tp);
int nanosleep(const struct timespec *rqtp, struct timespec *rmtp);
struct tm *localtime_r(const time_t *clock, struct tm *result);
struct tm *gmtime_r(const time_t *clock, struct tm *result);
size_t strftime(char *buf, size_t maxsize, const char *format, const struct tm *timeptr);

#ifdef __cplusplus
}
#endif
#endif
"#;

const HDR_UNISTD: &str = r#"#ifndef _OBUNTU_UNISTD_H
#define _OBUNTU_UNISTD_H
#include <stddef.h>
#include <stdint.h>
#include <sys/types.h>
#ifdef __cplusplus
extern "C" {
#endif

#define STDIN_FILENO  0
#define STDOUT_FILENO 1
#define STDERR_FILENO 2

#define F_OK 0
#define X_OK 1
#define W_OK 2
#define R_OK 4

ssize_t read(int fd, void *buf, size_t count);
ssize_t write(int fd, const void *buf, size_t count);
int close(int fd);
off_t lseek(int fd, off_t offset, int whence);
int access(const char *path, int mode);
int unlink(const char *path);
int rmdir(const char *path);
int chdir(const char *path);
char *getcwd(char *buf, size_t size);
pid_t getpid(void);
pid_t getppid(void);
uid_t getuid(void);
uid_t geteuid(void);
unsigned int sleep(unsigned int seconds);
int usleep(uint32_t usec);
int isatty(int fd);
int pipe(int fds[2]);
int dup(int oldfd);
int dup2(int oldfd, int newfd);
long sysconf(int name);
int getpagesize(void);

#ifdef __cplusplus
}
#endif
#endif
"#;

const HDR_FCNTL: &str = r#"#ifndef _OBUNTU_FCNTL_H
#define _OBUNTU_FCNTL_H
#include <sys/types.h>
#ifdef __cplusplus
extern "C" {
#endif
#define O_RDONLY   0x0000
#define O_WRONLY   0x0001
#define O_RDWR     0x0002
#define O_NONBLOCK 0x0004
#define O_APPEND   0x0008
#define O_CREAT    0x0200
#define O_TRUNC    0x0400
#define O_EXCL     0x0800
#define O_CLOEXEC  0x1000000

int open(const char *path, int oflag, ...);
int fcntl(int fd, int cmd, ...);
#ifdef __cplusplus
}
#endif
#endif
"#;

const HDR_SIGNAL: &str = r#"#ifndef _OBUNTU_SIGNAL_H
#define _OBUNTU_SIGNAL_H
#include <sys/types.h>
#ifdef __cplusplus
extern "C" {
#endif
#define SIGINT  2
#define SIGQUIT 3
#define SIGILL  4
#define SIGABRT 6
#define SIGKILL 9
#define SIGSEGV 11
#define SIGPIPE 13
#define SIGALRM 14
#define SIGTERM 15

typedef void (*sig_t)(int);
#define SIG_DFL ((sig_t)0)
#define SIG_IGN ((sig_t)1)
#define SIG_ERR ((sig_t)-1)

sig_t signal(int sig, sig_t func);
int raise(int sig);
int kill(pid_t pid, int sig);
#ifdef __cplusplus
}
#endif
#endif
"#;

const HDR_PTHREAD: &str = r#"#ifndef _OBUNTU_PTHREAD_H
#define _OBUNTU_PTHREAD_H
#include <stddef.h>
#include <stdint.h>
#include <time.h>
#ifdef __cplusplus
extern "C" {
#endif

typedef struct _opaque_pthread_t *pthread_t;
typedef struct { long __sig; char __opaque[56]; } pthread_attr_t;
typedef struct { long __sig; char __opaque[56]; } pthread_mutex_t;
typedef struct { long __sig; char __opaque[8];  } pthread_mutexattr_t;
typedef struct { long __sig; char __opaque[40]; } pthread_cond_t;
typedef struct { long __sig; char __opaque[8];  } pthread_condattr_t;
typedef struct { long __sig; char __opaque[192]; } pthread_rwlock_t;
typedef struct { long __sig; char __opaque[8];  } pthread_once_t;
typedef unsigned long pthread_key_t;

#define PTHREAD_MUTEX_INITIALIZER { 0x32AAABA7, {0} }
#define PTHREAD_COND_INITIALIZER  { 0x3CB0B1BB, {0} }
#define PTHREAD_ONCE_INIT         { 0x30B1BCBA, {0} }

int pthread_create(pthread_t *thread, const pthread_attr_t *attr, void *(*start_routine)(void *), void *arg);
int pthread_join(pthread_t thread, void **value_ptr);
int pthread_detach(pthread_t thread);
pthread_t pthread_self(void);
int pthread_equal(pthread_t t1, pthread_t t2);
int pthread_mutex_init(pthread_mutex_t *mutex, const pthread_mutexattr_t *attr);
int pthread_mutex_destroy(pthread_mutex_t *mutex);
int pthread_mutex_lock(pthread_mutex_t *mutex);
int pthread_mutex_trylock(pthread_mutex_t *mutex);
int pthread_mutex_unlock(pthread_mutex_t *mutex);
int pthread_cond_init(pthread_cond_t *cond, const pthread_condattr_t *attr);
int pthread_cond_destroy(pthread_cond_t *cond);
int pthread_cond_wait(pthread_cond_t *cond, pthread_mutex_t *mutex);
int pthread_cond_timedwait(pthread_cond_t *cond, pthread_mutex_t *mutex, const struct timespec *abstime);
int pthread_cond_signal(pthread_cond_t *cond);
int pthread_cond_broadcast(pthread_cond_t *cond);
int pthread_once(pthread_once_t *once_control, void (*init_routine)(void));
int pthread_key_create(pthread_key_t *key, void (*destructor)(void *));
int pthread_key_delete(pthread_key_t key);
void *pthread_getspecific(pthread_key_t key);
int pthread_setspecific(pthread_key_t key, const void *value);
int pthread_setname_np(const char *name);

#ifdef __cplusplus
}
#endif
#endif
"#;

const HDR_DLFCN: &str = r#"#ifndef _OBUNTU_DLFCN_H
#define _OBUNTU_DLFCN_H
#ifdef __cplusplus
extern "C" {
#endif
#define RTLD_LAZY    0x1
#define RTLD_NOW     0x2
#define RTLD_LOCAL   0x4
#define RTLD_GLOBAL  0x8
#define RTLD_DEFAULT ((void *)-2)

void *dlopen(const char *path, int mode);
void *dlsym(void *handle, const char *symbol);
int dlclose(void *handle);
char *dlerror(void);
#ifdef __cplusplus
}
#endif
#endif
"#;

const HDR_BLOCK: &str = r#"#ifndef _OBUNTU_BLOCK_H
#define _OBUNTU_BLOCK_H
#ifdef __cplusplus
extern "C" {
#endif
void *_Block_copy(const void *aBlock);
void _Block_release(const void *aBlock);
#define Block_copy(...) ((__typeof(__VA_ARGS__))_Block_copy((const void *)(__VA_ARGS__)))
#define Block_release(...) _Block_release((const void *)(__VA_ARGS__))
#ifdef __cplusplus
}
#endif
#endif
"#;

const HDR_SYS_TYPES: &str = r#"#ifndef _OBUNTU_SYS_TYPES_H
#define _OBUNTU_SYS_TYPES_H
#include <stdint.h>
#include <stddef.h>
typedef long           ssize_t;
typedef int64_t        off_t;
typedef int32_t        pid_t;
typedef uint32_t       uid_t;
typedef uint32_t       gid_t;
typedef uint16_t       mode_t;
typedef int32_t        dev_t;
typedef uint64_t       ino_t;
typedef uint16_t       nlink_t;
typedef uint32_t       socklen_t;
typedef uint8_t        sa_family_t;
#endif
"#;

const HDR_SYS_STAT: &str = r#"#ifndef _OBUNTU_SYS_STAT_H
#define _OBUNTU_SYS_STAT_H
#include <sys/types.h>
#include <time.h>
#ifdef __cplusplus
extern "C" {
#endif
#define S_IFMT   0170000
#define S_IFDIR  0040000
#define S_IFREG  0100000
#define S_IFLNK  0120000
#define S_ISDIR(m) (((m) & S_IFMT) == S_IFDIR)
#define S_ISREG(m) (((m) & S_IFMT) == S_IFREG)

struct stat {
    dev_t           st_dev;
    mode_t          st_mode;
    nlink_t         st_nlink;
    ino_t           st_ino;
    uid_t           st_uid;
    gid_t           st_gid;
    dev_t           st_rdev;
    struct timespec st_atimespec;
    struct timespec st_mtimespec;
    struct timespec st_ctimespec;
    struct timespec st_birthtimespec;
    off_t           st_size;
    int64_t         st_blocks;
    int32_t         st_blksize;
    uint32_t        st_flags;
    uint32_t        st_gen;
    int32_t         st_lspare;
    int64_t         st_qspare[2];
};

int stat(const char *path, struct stat *buf);
int fstat(int fd, struct stat *buf);
int lstat(const char *path, struct stat *buf);
int mkdir(const char *path, mode_t mode);
int chmod(const char *path, mode_t mode);
#ifdef __cplusplus
}
#endif
#endif
"#;

const HDR_SYS_TIME: &str = r#"#ifndef _OBUNTU_SYS_TIME_H
#define _OBUNTU_SYS_TIME_H
#include <time.h>
#ifdef __cplusplus
extern "C" {
#endif
struct timeval {
    time_t tv_sec;
    int    tv_usec;
};
int gettimeofday(struct timeval *tp, void *tzp);
#ifdef __cplusplus
}
#endif
#endif
"#;

const HDR_SYS_SYSCTL: &str = r#"#ifndef _OBUNTU_SYS_SYSCTL_H
#define _OBUNTU_SYS_SYSCTL_H
#include <stddef.h>
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif
int sysctl(int *name, unsigned int namelen, void *oldp, size_t *oldlenp, void *newp, size_t newlen);
int sysctlbyname(const char *name, void *oldp, size_t *oldlenp, void *newp, size_t newlen);
#ifdef __cplusplus
}
#endif
#endif
"#;

const HDR_SYS_MMAN: &str = r#"#ifndef _OBUNTU_SYS_MMAN_H
#define _OBUNTU_SYS_MMAN_H
#include <stddef.h>
#include <sys/types.h>
#ifdef __cplusplus
extern "C" {
#endif
#define PROT_NONE  0x00
#define PROT_READ  0x01
#define PROT_WRITE 0x02
#define PROT_EXEC  0x04
#define MAP_SHARED  0x0001
#define MAP_PRIVATE 0x0002
#define MAP_ANON    0x1000
#define MAP_FAILED  ((void *)-1)
void *mmap(void *addr, size_t len, int prot, int flags, int fd, off_t offset);
int munmap(void *addr, size_t len);
int mprotect(void *addr, size_t len, int prot);
#ifdef __cplusplus
}
#endif
#endif
"#;

const HDR_SYS_SOCKET: &str = r#"#ifndef _OBUNTU_SYS_SOCKET_H
#define _OBUNTU_SYS_SOCKET_H
#include <sys/types.h>
#ifdef __cplusplus
extern "C" {
#endif
#define AF_UNIX  1
#define AF_INET  2
#define AF_INET6 30
#define SOCK_STREAM 1
#define SOCK_DGRAM  2
struct sockaddr {
    uint8_t     sa_len;
    sa_family_t sa_family;
    char        sa_data[14];
};
int socket(int domain, int type, int protocol);
int bind(int s, const struct sockaddr *addr, socklen_t addrlen);
int listen(int s, int backlog);
int accept(int s, struct sockaddr *addr, socklen_t *addrlen);
int connect(int s, const struct sockaddr *addr, socklen_t addrlen);
ssize_t send(int s, const void *buf, size_t len, int flags);
ssize_t recv(int s, void *buf, size_t len, int flags);
#ifdef __cplusplus
}
#endif
#endif
"#;

const HDR_NETINET_IN: &str = r#"#ifndef _OBUNTU_NETINET_IN_H
#define _OBUNTU_NETINET_IN_H
#include <sys/socket.h>
struct in_addr { uint32_t s_addr; };
struct sockaddr_in {
    uint8_t        sin_len;
    sa_family_t    sin_family;
    uint16_t       sin_port;
    struct in_addr sin_addr;
    char           sin_zero[8];
};
#endif
"#;

const HDR_ARPA_INET: &str = r#"#ifndef _OBUNTU_ARPA_INET_H
#define _OBUNTU_ARPA_INET_H
#include <netinet/in.h>
#ifdef __cplusplus
extern "C" {
#endif
uint16_t htons(uint16_t hostshort);
uint32_t htonl(uint32_t hostlong);
uint16_t ntohs(uint16_t netshort);
uint32_t ntohl(uint32_t netlong);
int inet_pton(int af, const char *src, void *dst);
const char *inet_ntop(int af, const void *src, char *dst, socklen_t size);
#ifdef __cplusplus
}
#endif
#endif
"#;

const HDR_MACH_TIME: &str = r#"#ifndef _OBUNTU_MACH_TIME_H
#define _OBUNTU_MACH_TIME_H
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif
typedef struct mach_timebase_info {
    uint32_t numer;
    uint32_t denom;
} mach_timebase_info_data_t;
typedef mach_timebase_info_data_t *mach_timebase_info_t;
uint64_t mach_absolute_time(void);
uint64_t mach_continuous_time(void);
int mach_timebase_info(mach_timebase_info_t info);
#ifdef __cplusplus
}
#endif
#endif
"#;

const HDR_MACHO_DYLD: &str = r#"#ifndef _OBUNTU_MACHO_DYLD_H
#define _OBUNTU_MACHO_DYLD_H
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif
int _NSGetExecutablePath(char *buf, uint32_t *bufsize);
uint32_t _dyld_image_count(void);
const char *_dyld_get_image_name(uint32_t image_index);
#ifdef __cplusplus
}
#endif
#endif
"#;

const HDR_OS_LOCK: &str = r#"#ifndef _OBUNTU_OS_LOCK_H
#define _OBUNTU_OS_LOCK_H
#include <stdint.h>
#include <stdbool.h>
#ifdef __cplusplus
extern "C" {
#endif
typedef struct os_unfair_lock_s { uint32_t _os_unfair_lock_opaque; } os_unfair_lock;
typedef os_unfair_lock *os_unfair_lock_t;
#define OS_UNFAIR_LOCK_INIT ((os_unfair_lock){0})
void os_unfair_lock_lock(os_unfair_lock_t lock);
bool os_unfair_lock_trylock(os_unfair_lock_t lock);
void os_unfair_lock_unlock(os_unfair_lock_t lock);
#ifdef __cplusplus
}
#endif
#endif
"#;

const HDR_OBJC_OBJC: &str = r#"#ifndef _OBUNTU_OBJC_H
#define _OBUNTU_OBJC_H
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#if defined(__arm64__) || defined(__aarch64__)
typedef bool BOOL;
#else
typedef signed char BOOL;
#endif

#define YES ((BOOL)1)
#define NO  ((BOOL)0)

#ifndef __OBJC__
typedef struct objc_class *Class;
typedef struct objc_object { Class isa; } *id;
typedef struct objc_selector *SEL;
#endif

typedef id (*IMP)(id, SEL, ...);

#ifndef nil
#ifdef __cplusplus
#define nil nullptr
#else
#define nil ((id)0)
#endif
#endif

#ifndef Nil
#define Nil ((Class)0)
#endif

#endif
"#;

const HDR_OBJC_RUNTIME: &str = r#"#ifndef _OBUNTU_OBJC_RUNTIME_H
#define _OBUNTU_OBJC_RUNTIME_H
#include <objc/objc.h>
#ifdef __cplusplus
extern "C" {
#endif

typedef struct objc_method *Method;
typedef struct objc_ivar *Ivar;
typedef struct objc_property *objc_property_t;

Class objc_getClass(const char *name);
Class objc_lookUpClass(const char *name);
Class objc_getMetaClass(const char *name);
Class objc_allocateClassPair(Class superclass, const char *name, size_t extraBytes);
void objc_registerClassPair(Class cls);
const char *class_getName(Class cls);
Class class_getSuperclass(Class cls);
BOOL class_addMethod(Class cls, SEL name, IMP imp, const char *types);
Method class_getInstanceMethod(Class cls, SEL name);
Method class_getClassMethod(Class cls, SEL name);
IMP class_getMethodImplementation(Class cls, SEL name);
IMP method_getImplementation(Method m);
IMP method_setImplementation(Method m, IMP imp);
void method_exchangeImplementations(Method m1, Method m2);
Class object_getClass(id obj);
const char *object_getClassName(id obj);
SEL sel_registerName(const char *str);
const char *sel_getName(SEL sel);
IMP imp_implementationWithBlock(id block);
id imp_getBlock(IMP anImp);
BOOL imp_removeBlock(IMP anImp);
void objc_setAssociatedObject(id object, const void *key, id value, uintptr_t policy);
id objc_getAssociatedObject(id object, const void *key);

enum {
    OBJC_ASSOCIATION_ASSIGN = 0,
    OBJC_ASSOCIATION_RETAIN_NONATOMIC = 1,
    OBJC_ASSOCIATION_COPY_NONATOMIC = 3,
    OBJC_ASSOCIATION_RETAIN = 01401,
    OBJC_ASSOCIATION_COPY = 01403
};

#ifdef __cplusplus
}
#endif
#endif
"#;

const HDR_OBJC_MESSAGE: &str = r#"#ifndef _OBUNTU_OBJC_MESSAGE_H
#define _OBUNTU_OBJC_MESSAGE_H
#include <objc/objc.h>
#ifdef __cplusplus
extern "C" {
#endif
struct objc_super {
    id receiver;
    Class super_class;
};
void objc_msgSend(void);
void objc_msgSendSuper(void);
void objc_msgSendSuper2(void);
#if defined(__x86_64__)
void objc_msgSend_stret(void);
void objc_msgSend_fpret(void);
#endif
#ifdef __cplusplus
}
#endif
#endif
"#;

const HDR_OBJC_NSOBJECT: &str = r#"#ifndef _OBUNTU_OBJC_NSOBJECT_H
#define _OBUNTU_OBJC_NSOBJECT_H
#include <objc/objc.h>
#ifdef __OBJC__
@class NSString;
@protocol NSObject
- (BOOL)isEqual:(id)object;
- (unsigned long)hash;
- (Class)superclass;
- (Class)class;
- (instancetype)self;
- (BOOL)isKindOfClass:(Class)aClass;
- (BOOL)isMemberOfClass:(Class)aClass;
- (BOOL)respondsToSelector:(SEL)aSelector;
- (NSString *)description;
@end

__attribute__((objc_root_class))
@interface NSObject <NSObject> {
    Class isa;
}
+ (instancetype)alloc;
+ (instancetype)new;
- (instancetype)init;
+ (Class)class;
+ (Class)superclass;
- (instancetype)retain;
- (oneway void)release;
- (instancetype)autorelease;
- (unsigned long)retainCount;
- (void)dealloc;
- (id)copy;
- (id)mutableCopy;
@end
#endif
#endif
"#;

const HDR_DISPATCH: &str = r#"#ifndef _OBUNTU_DISPATCH_H
#define _OBUNTU_DISPATCH_H
#include <stdint.h>
#include <stddef.h>
#ifdef __cplusplus
extern "C" {
#endif

typedef void *dispatch_object_t;
typedef void *dispatch_queue_t;
typedef void *dispatch_queue_attr_t;
typedef void *dispatch_group_t;
typedef void *dispatch_semaphore_t;
typedef void *dispatch_source_t;
typedef uint64_t dispatch_time_t;
typedef long dispatch_once_t;
typedef void (^dispatch_block_t)(void);

#define DISPATCH_TIME_NOW     0ULL
#define DISPATCH_TIME_FOREVER (~0ULL)
#define NSEC_PER_SEC          1000000000ULL
#define NSEC_PER_MSEC         1000000ULL
#define DISPATCH_QUEUE_SERIAL NULL

#define DISPATCH_QUEUE_PRIORITY_HIGH       2
#define DISPATCH_QUEUE_PRIORITY_DEFAULT    0
#define DISPATCH_QUEUE_PRIORITY_LOW      (-2)
#define DISPATCH_QUEUE_PRIORITY_BACKGROUND (-32768)

extern struct dispatch_queue_s _dispatch_main_q;
#define dispatch_get_main_queue() ((dispatch_queue_t)&_dispatch_main_q)

dispatch_queue_t dispatch_queue_create(const char *label, dispatch_queue_attr_t attr);
dispatch_queue_t dispatch_get_global_queue(long identifier, unsigned long flags);
void dispatch_async(dispatch_queue_t queue, dispatch_block_t block);
void dispatch_sync(dispatch_queue_t queue, dispatch_block_t block);
void dispatch_after(dispatch_time_t when, dispatch_queue_t queue, dispatch_block_t block);
void dispatch_once(dispatch_once_t *predicate, dispatch_block_t block);
void dispatch_apply(size_t iterations, dispatch_queue_t queue, void (^block)(size_t));
dispatch_time_t dispatch_time(dispatch_time_t when, int64_t delta);
dispatch_group_t dispatch_group_create(void);
void dispatch_group_enter(dispatch_group_t group);
void dispatch_group_leave(dispatch_group_t group);
long dispatch_group_wait(dispatch_group_t group, dispatch_time_t timeout);
void dispatch_group_async(dispatch_group_t group, dispatch_queue_t queue, dispatch_block_t block);
dispatch_semaphore_t dispatch_semaphore_create(long value);
long dispatch_semaphore_wait(dispatch_semaphore_t dsema, dispatch_time_t timeout);
long dispatch_semaphore_signal(dispatch_semaphore_t dsema);
void dispatch_release(dispatch_object_t object);
void dispatch_retain(dispatch_object_t object);

#ifdef __cplusplus
}
#endif
#endif
"#;

const MODULEMAP_USR: &str = r#"module Darwin [system] {
  header "stdio.h"
  header "stdlib.h"
  header "string.h"
  header "math.h"
  header "unistd.h"
  header "fcntl.h"
  header "pthread.h"
  export *
}
module ObjectiveC [system] {
  header "objc/objc.h"
  header "objc/runtime.h"
  header "objc/message.h"
  header "objc/NSObject.h"
  export *
}
module Dispatch [system] {
  header "dispatch/dispatch.h"
  export *
}
"#;

const HDR_COREFOUNDATION: &str = r#"#ifndef _OBUNTU_COREFOUNDATION_H
#define _OBUNTU_COREFOUNDATION_H
#include <stdint.h>
#include <stddef.h>
#include <stdbool.h>
#ifdef __cplusplus
extern "C" {
#endif

typedef const void *CFTypeRef;
typedef const struct __CFAllocator *CFAllocatorRef;
typedef const struct __CFString *CFStringRef;
typedef struct __CFString *CFMutableStringRef;
typedef const struct __CFArray *CFArrayRef;
typedef struct __CFArray *CFMutableArrayRef;
typedef const struct __CFDictionary *CFDictionaryRef;
typedef struct __CFDictionary *CFMutableDictionaryRef;
typedef const struct __CFData *CFDataRef;
typedef struct __CFData *CFMutableDataRef;
typedef const struct __CFURL *CFURLRef;
typedef struct __CFRunLoop *CFRunLoopRef;
typedef long CFIndex;
typedef struct { CFIndex location; CFIndex length; } CFRange;
static inline CFRange CFRangeMake(CFIndex loc, CFIndex len) { CFRange r = { loc, len }; return r; }
typedef double CFTimeInterval;
typedef double CFAbsoluteTime;
typedef unsigned char Boolean;

extern const CFAllocatorRef kCFAllocatorDefault;
extern const CFStringRef kCFRunLoopCommonModes;
extern const CFStringRef kCFRunLoopDefaultMode;

CFTypeRef CFRetain(CFTypeRef cf);
void CFRelease(CFTypeRef cf);
CFIndex CFGetRetainCount(CFTypeRef cf);
CFRunLoopRef CFRunLoopGetMain(void);
CFRunLoopRef CFRunLoopGetCurrent(void);
void CFRunLoopRun(void);
void CFRunLoopStop(CFRunLoopRef rl);
CFAbsoluteTime CFAbsoluteTimeGetCurrent(void);
CFStringRef CFStringCreateWithCString(CFAllocatorRef alloc, const char *cStr, uint32_t encoding);
CFIndex CFStringGetLength(CFStringRef theString);

#ifdef __cplusplus
}
#endif
#endif
"#;

const HDR_FOUNDATION: &str = r#"#ifndef _OBUNTU_FOUNDATION_H
#define _OBUNTU_FOUNDATION_H

#include <TargetConditionals.h>
#include <Availability.h>
#include <CoreFoundation/CoreFoundation.h>
#include <objc/objc.h>
#include <objc/runtime.h>
#include <objc/NSObject.h>
#include <dispatch/dispatch.h>

typedef long          NSInteger;
typedef unsigned long NSUInteger;
typedef double        NSTimeInterval;

typedef struct _NSRange {
    NSUInteger location;
    NSUInteger length;
} NSRange;

static inline NSRange NSMakeRange(NSUInteger loc, NSUInteger len) {
    NSRange r = { loc, len };
    return r;
}

#ifdef __OBJC__
@class NSString, NSMutableString, NSArray, NSMutableArray, NSDictionary, NSMutableDictionary;
@class NSSet, NSMutableSet, NSNumber, NSValue, NSData, NSMutableData, NSDate, NSError;
@class NSURL, NSURLRequest, NSURLResponse, NSHTTPURLResponse, NSURLSession, NSURLSessionTask, NSURLSessionDataTask;
@class NSTimer, NSRunLoop, NSBundle, NSProcessInfo, NSThread, NSNotification, NSNotificationCenter;
@class NSAttributedString, NSMutableAttributedString, NSFileManager, NSException, NSIndexPath;

typedef NSString *NSAttributedStringKey;
typedef NSString *NSNotificationName;
typedef NSString *NSRunLoopMode;

extern NSRunLoopMode const NSDefaultRunLoopMode;
extern NSRunLoopMode const NSRunLoopCommonModes;
extern void NSLog(NSString *format, ...);

@interface NSString : NSObject
+ (instancetype)string;
+ (instancetype)stringWithUTF8String:(const char *)cString;
+ (instancetype)stringWithFormat:(NSString *)format, ...;
+ (instancetype)stringWithContentsOfFile:(NSString *)path encoding:(NSUInteger)enc error:(NSError **)error;
- (instancetype)initWithUTF8String:(const char *)cString;
- (instancetype)initWithFormat:(NSString *)format, ...;
- (NSUInteger)length;
- (const char *)UTF8String;
- (BOOL)isEqualToString:(NSString *)aString;
- (NSString *)stringByAppendingString:(NSString *)aString;
- (NSString *)stringByAppendingPathComponent:(NSString *)str;
- (NSString *)lastPathComponent;
- (NSString *)stringByDeletingLastPathComponent;
- (NSArray *)componentsSeparatedByString:(NSString *)separator;
- (BOOL)hasPrefix:(NSString *)str;
- (BOOL)hasSuffix:(NSString *)str;
- (NSInteger)integerValue;
- (double)doubleValue;
- (float)floatValue;
@end

enum {
    NSUTF8StringEncoding = 4
};

@interface NSConstantString : NSString
@end

@interface NSMutableString : NSString
+ (instancetype)stringWithCapacity:(NSUInteger)capacity;
- (void)appendString:(NSString *)aString;
- (void)appendFormat:(NSString *)format, ...;
@end

@interface NSNumber : NSObject
+ (NSNumber *)numberWithBool:(BOOL)value;
+ (NSNumber *)numberWithInt:(int)value;
+ (NSNumber *)numberWithInteger:(NSInteger)value;
+ (NSNumber *)numberWithUnsignedInteger:(NSUInteger)value;
+ (NSNumber *)numberWithFloat:(float)value;
+ (NSNumber *)numberWithDouble:(double)value;
- (BOOL)boolValue;
- (int)intValue;
- (NSInteger)integerValue;
- (NSUInteger)unsignedIntegerValue;
- (float)floatValue;
- (double)doubleValue;
- (NSString *)stringValue;
@end

@interface NSArray : NSObject
+ (instancetype)array;
+ (instancetype)arrayWithObject:(id)anObject;
+ (instancetype)arrayWithObjects:(id)firstObj, ... __attribute__((sentinel));
+ (instancetype)arrayWithObjects:(const id *)objects count:(NSUInteger)cnt;
- (NSUInteger)count;
- (id)objectAtIndex:(NSUInteger)index;
- (id)objectAtIndexedSubscript:(NSUInteger)idx;
- (id)firstObject;
- (id)lastObject;
- (BOOL)containsObject:(id)anObject;
@end

@interface NSMutableArray : NSArray
+ (instancetype)arrayWithCapacity:(NSUInteger)numItems;
- (void)addObject:(id)anObject;
- (void)insertObject:(id)anObject atIndex:(NSUInteger)index;
- (void)removeObjectAtIndex:(NSUInteger)index;
- (void)removeLastObject;
- (void)removeAllObjects;
@end

@interface NSDictionary : NSObject
+ (instancetype)dictionary;
+ (instancetype)dictionaryWithObjects:(const id *)objects forKeys:(const id *)keys count:(NSUInteger)cnt;
+ (instancetype)dictionaryWithObject:(id)object forKey:(id)key;
- (NSUInteger)count;
- (id)objectForKey:(id)aKey;
- (id)objectForKeyedSubscript:(id)key;
- (NSArray *)allKeys;
- (NSArray *)allValues;
@end

@interface NSMutableDictionary : NSDictionary
+ (instancetype)dictionaryWithCapacity:(NSUInteger)numItems;
- (void)setObject:(id)anObject forKey:(id)aKey;
- (void)setObject:(id)obj forKeyedSubscript:(id)key;
- (void)removeObjectForKey:(id)aKey;
- (void)removeAllObjects;
@end

@interface NSSet : NSObject
+ (instancetype)setWithObject:(id)object;
+ (instancetype)setWithArray:(NSArray *)array;
- (NSUInteger)count;
- (id)anyObject;
- (NSArray *)allObjects;
@end

@interface NSData : NSObject
+ (instancetype)data;
+ (instancetype)dataWithBytes:(const void *)bytes length:(NSUInteger)length;
+ (instancetype)dataWithContentsOfFile:(NSString *)path;
- (NSUInteger)length;
- (const void *)bytes;
@end

@interface NSMutableData : NSData
+ (instancetype)dataWithLength:(NSUInteger)length;
- (void *)mutableBytes;
- (void)appendBytes:(const void *)bytes length:(NSUInteger)length;
@end

@interface NSDate : NSObject
+ (instancetype)date;
+ (instancetype)dateWithTimeIntervalSinceNow:(NSTimeInterval)secs;
- (NSTimeInterval)timeIntervalSince1970;
- (NSTimeInterval)timeIntervalSinceNow;
- (NSTimeInterval)timeIntervalSinceDate:(NSDate *)anotherDate;
@end

@interface NSError : NSObject
+ (instancetype)errorWithDomain:(NSString *)domain code:(NSInteger)code userInfo:(NSDictionary *)dict;
- (NSString *)domain;
- (NSInteger)code;
- (NSString *)localizedDescription;
@end

@interface NSURL : NSObject
+ (instancetype)URLWithString:(NSString *)URLString;
+ (instancetype)fileURLWithPath:(NSString *)path;
- (NSString *)absoluteString;
- (NSString *)path;
- (NSString *)scheme;
- (NSString *)host;
- (NSString *)lastPathComponent;
@end

@interface NSURLRequest : NSObject
+ (instancetype)requestWithURL:(NSURL *)URL;
- (NSURL *)URL;
@end

@interface NSURLResponse : NSObject
- (NSURL *)URL;
- (NSString *)MIMEType;
@end

@interface NSHTTPURLResponse : NSURLResponse
- (NSInteger)statusCode;
- (NSDictionary *)allHeaderFields;
@end

@interface NSURLSessionTask : NSObject
- (void)resume;
- (void)cancel;
@end

@interface NSURLSessionDataTask : NSURLSessionTask
@end

@interface NSURLSession : NSObject
+ (NSURLSession *)sharedSession;
- (NSURLSessionDataTask *)dataTaskWithURL:(NSURL *)url;
- (NSURLSessionDataTask *)dataTaskWithURL:(NSURL *)url
                        completionHandler:(void (^)(NSData *data, NSURLResponse *response, NSError *error))completionHandler;
- (NSURLSessionDataTask *)dataTaskWithRequest:(NSURLRequest *)request
                            completionHandler:(void (^)(NSData *data, NSURLResponse *response, NSError *error))completionHandler;
@end

@interface NSTimer : NSObject
+ (NSTimer *)scheduledTimerWithTimeInterval:(NSTimeInterval)ti
                                     target:(id)aTarget
                                   selector:(SEL)aSelector
                                   userInfo:(id)userInfo
                                    repeats:(BOOL)yesOrNo;
+ (NSTimer *)scheduledTimerWithTimeInterval:(NSTimeInterval)interval
                                    repeats:(BOOL)repeats
                                      block:(void (^)(NSTimer *timer))block;
- (void)invalidate;
- (BOOL)isValid;
- (id)userInfo;
@end

@interface NSRunLoop : NSObject
+ (NSRunLoop *)mainRunLoop;
+ (NSRunLoop *)currentRunLoop;
- (void)addTimer:(NSTimer *)timer forMode:(NSRunLoopMode)mode;
- (void)runUntilDate:(NSDate *)limitDate;
@end

@interface NSBundle : NSObject
+ (NSBundle *)mainBundle;
- (NSString *)bundlePath;
- (NSString *)resourcePath;
- (NSString *)bundleIdentifier;
- (NSString *)pathForResource:(NSString *)name ofType:(NSString *)ext;
- (NSURL *)URLForResource:(NSString *)name withExtension:(NSString *)ext;
- (NSDictionary *)infoDictionary;
@end

@interface NSProcessInfo : NSObject
+ (NSProcessInfo *)processInfo;
- (NSString *)processName;
- (NSArray *)arguments;
- (NSDictionary *)environment;
- (NSUInteger)processorCount;
- (unsigned long long)physicalMemory;
- (NSString *)operatingSystemVersionString;
@end

@interface NSThread : NSObject
+ (BOOL)isMainThread;
+ (void)sleepForTimeInterval:(NSTimeInterval)ti;
@end

@interface NSNotification : NSObject
- (NSNotificationName)name;
- (id)object;
- (NSDictionary *)userInfo;
@end

@interface NSNotificationCenter : NSObject
+ (NSNotificationCenter *)defaultCenter;
- (void)addObserver:(id)observer selector:(SEL)aSelector name:(NSNotificationName)aName object:(id)anObject;
- (void)postNotificationName:(NSNotificationName)aName object:(id)anObject;
- (void)removeObserver:(id)observer;
@end

@interface NSAttributedString : NSObject
- (instancetype)initWithString:(NSString *)str;
- (instancetype)initWithString:(NSString *)str attributes:(NSDictionary *)attrs;
- (NSString *)string;
- (NSUInteger)length;
@end

@interface NSMutableAttributedString : NSAttributedString
- (void)addAttribute:(NSAttributedStringKey)name value:(id)value range:(NSRange)range;
- (void)addAttributes:(NSDictionary *)attrs range:(NSRange)range;
- (void)appendAttributedString:(NSAttributedString *)attrString;
@end

@interface NSAutoreleasePool : NSObject
- (void)drain;
@end

@interface NSJSONSerialization : NSObject
+ (NSData *)dataWithJSONObject:(id)obj options:(NSUInteger)opt error:(NSError **)error;
+ (id)JSONObjectWithData:(NSData *)data options:(NSUInteger)opt error:(NSError **)error;
@end

@interface NSFileManager : NSObject
+ (NSFileManager *)defaultManager;
- (BOOL)fileExistsAtPath:(NSString *)path;
- (NSArray *)contentsOfDirectoryAtPath:(NSString *)path error:(NSError **)error;
@end

@interface NSException : NSObject
+ (NSException *)exceptionWithName:(NSString *)name reason:(NSString *)reason userInfo:(NSDictionary *)userInfo;
- (NSString *)name;
- (NSString *)reason;
- (void)raise;
@end

@interface NSIndexPath : NSObject
+ (instancetype)indexPathForItem:(NSInteger)item inSection:(NSInteger)section;
- (NSInteger)item;
- (NSInteger)section;
@end
#endif /* __OBJC__ */

#endif
"#;

const HDR_COREGRAPHICS: &str = r#"#ifndef _OBUNTU_COREGRAPHICS_H
#define _OBUNTU_COREGRAPHICS_H
#include <CoreFoundation/CoreFoundation.h>
#include <stdint.h>
#include <stddef.h>
#include <stdbool.h>
#ifdef __cplusplus
extern "C" {
#endif

typedef double CGFloat;

typedef struct CGPoint {
    CGFloat x;
    CGFloat y;
} CGPoint;

typedef struct CGSize {
    CGFloat width;
    CGFloat height;
} CGSize;

typedef struct CGRect {
    CGPoint origin;
    CGSize  size;
} CGRect;

typedef struct CGAffineTransform {
    CGFloat a, b, c, d, tx, ty;
} CGAffineTransform;

static inline CGPoint CGPointMake(CGFloat x, CGFloat y) { CGPoint p = {x, y}; return p; }
static inline CGSize  CGSizeMake(CGFloat w, CGFloat h)  { CGSize s = {w, h}; return s; }
static inline CGRect  CGRectMake(CGFloat x, CGFloat y, CGFloat w, CGFloat h) {
    CGRect r = {{x, y}, {w, h}};
    return r;
}

typedef struct CGContext *CGContextRef;
typedef struct CGColor *CGColorRef;
typedef struct CGColorSpace *CGColorSpaceRef;
typedef const struct CGPath *CGPathRef;
typedef struct CGPath *CGMutablePathRef;
typedef struct CGGradient *CGGradientRef;
typedef struct CGImage *CGImageRef;
typedef struct CGFont *CGFontRef;

typedef uint32_t CGGradientDrawingOptions;
enum {
    kCGGradientDrawsBeforeStartLocation = (1 << 0),
    kCGGradientDrawsAfterEndLocation    = (1 << 1)
};

typedef int32_t CGLineCap;
enum { kCGLineCapButt = 0, kCGLineCapRound = 1, kCGLineCapSquare = 2 };

typedef int32_t CGLineJoin;
enum { kCGLineJoinMiter = 0, kCGLineJoinRound = 1, kCGLineJoinBevel = 2 };

CGColorSpaceRef CGColorSpaceCreateDeviceRGB(void);
CGColorSpaceRef CGColorSpaceCreateWithName(CFStringRef name);
void CGColorSpaceRelease(CGColorSpaceRef space);

CGColorRef CGColorCreate(CGColorSpaceRef space, const CGFloat *components);
CGColorRef CGColorCreateGenericRGB(CGFloat red, CGFloat green, CGFloat blue, CGFloat alpha);
void CGColorRelease(CGColorRef color);

CGGradientRef CGGradientCreateWithColors(
    CGColorSpaceRef space, CFArrayRef colors, const CGFloat *locations);

CGMutablePathRef CGPathCreateMutable(void);
CGPathRef CGPathCreateWithRect(CGRect rect, const CGAffineTransform *transform);
CGPathRef CGPathCreateWithEllipseInRect(CGRect rect, const CGAffineTransform *transform);
CGPathRef CGPathCreateWithRoundedRect(CGRect rect, CGFloat cornerWidth, CGFloat cornerHeight, const CGAffineTransform *transform);
void CGPathMoveToPoint(CGMutablePathRef path, const CGAffineTransform *m, CGFloat x, CGFloat y);
void CGPathAddLineToPoint(CGMutablePathRef path, const CGAffineTransform *m, CGFloat x, CGFloat y);
void CGPathAddArc(CGMutablePathRef path, const CGAffineTransform *m, CGFloat x, CGFloat y, CGFloat radius, CGFloat startAngle, CGFloat endAngle, bool clockwise);
void CGPathCloseSubpath(CGMutablePathRef path);
void CGPathRelease(CGPathRef path);

void CGContextSaveGState(CGContextRef c);
void CGContextRestoreGState(CGContextRef c);
void CGContextTranslateCTM(CGContextRef c, CGFloat tx, CGFloat ty);
void CGContextScaleCTM(CGContextRef c, CGFloat sx, CGFloat sy);
void CGContextRotateCTM(CGContextRef c, CGFloat angle);
void CGContextSetRGBFillColor(CGContextRef c, CGFloat red, CGFloat green, CGFloat blue, CGFloat alpha);
void CGContextSetRGBStrokeColor(CGContextRef c, CGFloat red, CGFloat green, CGFloat blue, CGFloat alpha);
void CGContextSetFillColorWithColor(CGContextRef c, CGColorRef color);
void CGContextSetStrokeColorWithColor(CGContextRef c, CGColorRef color);
void CGContextSetLineWidth(CGContextRef c, CGFloat width);
void CGContextSetLineCap(CGContextRef c, CGLineCap cap);
void CGContextSetLineJoin(CGContextRef c, CGLineJoin join);
void CGContextSetAlpha(CGContextRef c, CGFloat alpha);
void CGContextBeginPath(CGContextRef c);
void CGContextMoveToPoint(CGContextRef c, CGFloat x, CGFloat y);
void CGContextAddLineToPoint(CGContextRef c, CGFloat x, CGFloat y);
void CGContextAddCurveToPoint(CGContextRef c, CGFloat cp1x, CGFloat cp1y, CGFloat cp2x, CGFloat cp2y, CGFloat x, CGFloat y);
void CGContextAddArc(CGContextRef c, CGFloat x, CGFloat y, CGFloat radius, CGFloat startAngle, CGFloat endAngle, int clockwise);
void CGContextAddRect(CGContextRef c, CGRect rect);
void CGContextAddEllipseInRect(CGContextRef c, CGRect rect);
void CGContextAddPath(CGContextRef c, CGPathRef path);
void CGContextClosePath(CGContextRef c);
void CGContextFillPath(CGContextRef c);
void CGContextStrokePath(CGContextRef c);
void CGContextFillRect(CGContextRef c, CGRect rect);
void CGContextStrokeRect(CGContextRef c, CGRect rect);
void CGContextStrokeRectWithWidth(CGContextRef c, CGRect rect, CGFloat width);
void CGContextFillEllipseInRect(CGContextRef c, CGRect rect);
void CGContextStrokeEllipseInRect(CGContextRef c, CGRect rect);
void CGContextClearRect(CGContextRef c, CGRect rect);
void CGContextClip(CGContextRef c);
void CGContextClipToRect(CGContextRef c, CGRect rect);
void CGContextDrawLinearGradient(CGContextRef c, CGGradientRef gradient, CGPoint startPoint, CGPoint endPoint, CGGradientDrawingOptions options);
void CGContextDrawRadialGradient(CGContextRef c, CGGradientRef gradient, CGPoint startCenter, CGFloat startRadius, CGPoint endCenter, CGFloat endRadius, CGGradientDrawingOptions options);
void CGContextDrawImage(CGContextRef c, CGRect rect, CGImageRef image);
void CGContextSetTextPosition(CGContextRef c, CGFloat x, CGFloat y);
void CGContextFlush(CGContextRef c);
void CGContextRelease(CGContextRef c);

#ifdef __cplusplus
}
#endif
#endif
"#;

const HDR_CORETEXT: &str = r#"#ifndef _OBUNTU_CORETEXT_H
#define _OBUNTU_CORETEXT_H
#include <CoreFoundation/CoreFoundation.h>
#include <CoreGraphics/CoreGraphics.h>
#ifdef __cplusplus
extern "C" {
#endif
typedef const struct __CTFont *CTFontRef;
typedef const struct __CTLine *CTLineRef;
typedef const struct __CTFramesetter *CTFramesetterRef;
typedef const struct __CTFrame *CTFrameRef;
extern const CFStringRef kCTFontAttributeName;
extern const CFStringRef kCTForegroundColorAttributeName;
CTFontRef CTFontCreateWithName(CFStringRef name, CGFloat size, const CGAffineTransform *matrix);
CTLineRef CTLineCreateWithAttributedString(CFTypeRef attrString);
void CTLineDraw(CTLineRef line, CGContextRef context);
double CTLineGetTypographicBounds(CTLineRef line, CGFloat *ascent, CGFloat *descent, CGFloat *leading);
CTFramesetterRef CTFramesetterCreateWithAttributedString(CFTypeRef attrString);
CTFrameRef CTFramesetterCreateFrame(CTFramesetterRef framesetter, CFRange stringRange, CGPathRef path, CFDictionaryRef frameAttributes);
void CTFrameDraw(CTFrameRef frame, CGContextRef context);
#ifdef __cplusplus
}
#endif
#endif
"#;

const HDR_QUARTZCORE: &str = r#"#ifndef _OBUNTU_QUARTZCORE_H
#define _OBUNTU_QUARTZCORE_H
#include <Foundation/Foundation.h>
#include <CoreGraphics/CoreGraphics.h>

typedef struct CATransform3D {
    CGFloat m11, m12, m13, m14;
    CGFloat m21, m22, m23, m24;
    CGFloat m31, m32, m33, m34;
    CGFloat m41, m42, m43, m44;
} CATransform3D;

#ifdef __cplusplus
extern "C" {
#endif
extern CATransform3D CATransform3DMakeRotation(CGFloat angle, CGFloat x, CGFloat y, CGFloat z);
extern CATransform3D CATransform3DMakeScale(CGFloat sx, CGFloat sy, CGFloat sz);
extern CATransform3D CATransform3DMakeTranslation(CGFloat tx, CGFloat ty, CGFloat tz);
extern CFTimeInterval CACurrentMediaTime(void);
#ifdef __cplusplus
}
#endif

#ifdef __OBJC__
@protocol MTLDevice, MTLTexture;

@protocol CAMetalDrawable <NSObject>
- (id<MTLTexture>)texture;
- (id)layer;
- (void)present;
@end

@interface CAAnimation : NSObject
- (void)setDuration:(CFTimeInterval)d;
- (void)setRepeatCount:(float)n;
- (void)setAutoreverses:(BOOL)b;
- (void)setDelegate:(id)d;
@end

@interface CABasicAnimation : CAAnimation
+ (instancetype)animationWithKeyPath:(NSString *)path;
- (void)setFromValue:(id)v;
- (void)setToValue:(id)v;
@end

@interface CALayer : NSObject
+ (instancetype)layer;
- (void)setFrame:(CGRect)frame;
- (CGRect)frame;
- (void)setBounds:(CGRect)bounds;
- (CGRect)bounds;
- (void)setBackgroundColor:(CGColorRef)color;
- (void)setCornerRadius:(CGFloat)radius;
- (void)setBorderWidth:(CGFloat)width;
- (void)setBorderColor:(CGColorRef)color;
- (void)setMasksToBounds:(BOOL)masks;
- (void)setOpaque:(BOOL)opaque;
- (void)setOpacity:(float)opacity;
- (void)setContentsScale:(CGFloat)scale;
- (void)addSublayer:(CALayer *)layer;
- (void)setTransform:(CATransform3D)transform;
- (void)addAnimation:(CAAnimation *)anim forKey:(NSString *)key;
- (void)setNeedsDisplay;
@end

@interface CAMetalLayer : CALayer
- (void)setDevice:(id<MTLDevice>)device;
- (id<MTLDevice>)device;
- (void)setPixelFormat:(NSUInteger)pixelFormat;
- (NSUInteger)pixelFormat;
- (void)setDrawableSize:(CGSize)size;
- (CGSize)drawableSize;
- (void)setFramebufferOnly:(BOOL)framebufferOnly;
- (id<CAMetalDrawable>)nextDrawable;
@end

@interface CAGradientLayer : CALayer
- (void)setColors:(NSArray *)colors;
- (void)setStartPoint:(CGPoint)point;
- (void)setEndPoint:(CGPoint)point;
@end

@interface CAShapeLayer : CALayer
- (void)setPath:(CGPathRef)path;
- (void)setFillColor:(CGColorRef)color;
- (void)setStrokeColor:(CGColorRef)color;
- (void)setLineWidth:(CGFloat)width;
@end

@interface CATextLayer : CALayer
- (void)setString:(id)string;
- (void)setFontSize:(CGFloat)fontSize;
- (void)setForegroundColor:(CGColorRef)color;
@end
#endif
#endif
"#;

const HDR_APPKIT: &str = r#"#ifndef _OBUNTU_APPKIT_H
#define _OBUNTU_APPKIT_H
#include <Foundation/Foundation.h>
#include <CoreGraphics/CoreGraphics.h>
#include <CoreText/CoreText.h>
#include <QuartzCore/QuartzCore.h>

typedef CGPoint NSPoint;
typedef CGSize  NSSize;
typedef CGRect  NSRect;

static inline NSPoint NSMakePoint(CGFloat x, CGFloat y) { return CGPointMake(x, y); }
static inline NSSize  NSMakeSize(CGFloat w, CGFloat h)  { return CGSizeMake(w, h); }
static inline NSRect  NSMakeRect(CGFloat x, CGFloat y, CGFloat w, CGFloat h) { return CGRectMake(x, y, w, h); }

typedef NSUInteger NSWindowStyleMask;
enum {
    NSWindowStyleMaskBorderless     = 0,
    NSWindowStyleMaskTitled         = 1 << 0,
    NSWindowStyleMaskClosable       = 1 << 1,
    NSWindowStyleMaskMiniaturizable = 1 << 2,
    NSWindowStyleMaskResizable      = 1 << 3
};

typedef NSUInteger NSBackingStoreType;
enum {
    NSBackingStoreBuffered = 2
};

typedef NSInteger NSApplicationActivationPolicy;
enum {
    NSApplicationActivationPolicyRegular    = 0,
    NSApplicationActivationPolicyAccessory  = 1,
    NSApplicationActivationPolicyProhibited = 2
};

typedef NSUInteger NSAutoresizingMaskOptions;
enum {
    NSViewNotSizable     = 0,
    NSViewMinXMargin     = 1,
    NSViewWidthSizable   = 2,
    NSViewMaxXMargin     = 4,
    NSViewMinYMargin     = 8,
    NSViewHeightSizable  = 16,
    NSViewMaxYMargin     = 32
};

typedef NSInteger NSControlStateValue;
enum {
    NSControlStateValueOff   = 0,
    NSControlStateValueOn    = 1,
    NSControlStateValueMixed = -1
};

typedef NSInteger NSUserInterfaceLayoutOrientation;
enum {
    NSUserInterfaceLayoutOrientationHorizontal = 0,
    NSUserInterfaceLayoutOrientationVertical   = 1
};

#ifdef __cplusplus
extern "C" {
#endif
extern int NSApplicationMain(int argc, const char *argv[]);
#ifdef __cplusplus
}
#endif

#ifdef __OBJC__
@class NSApplication, NSWindow, NSView, NSViewController, NSControl, NSButton, NSTextField;
@class NSSlider, NSSegmentedControl, NSStackView, NSScrollView, NSTableView, NSTableColumn;
@class NSMenu, NSMenuItem, NSColor, NSFont, NSBezierPath, NSGraphicsContext, NSEvent, NSImage;
@class NSToolbar, NSToolbarItem, NSProgressIndicator, NSBox, NSScreen;

extern NSApplication *NSApp;
extern NSAttributedStringKey const NSFontAttributeName;
extern NSAttributedStringKey const NSForegroundColorAttributeName;
extern NSAttributedStringKey const NSBackgroundColorAttributeName;
extern NSAttributedStringKey const NSUnderlineStyleAttributeName;
extern NSAttributedStringKey const NSStrikethroughStyleAttributeName;

@interface NSString (NSStringDrawing)
- (void)drawAtPoint:(NSPoint)point withAttributes:(NSDictionary *)attrs;
- (void)drawInRect:(NSRect)rect withAttributes:(NSDictionary *)attrs;
- (NSSize)sizeWithAttributes:(NSDictionary *)attrs;
@end

@interface NSAttributedString (NSAttributedStringDrawing)
- (void)drawAtPoint:(NSPoint)point;
- (void)drawInRect:(NSRect)rect;
- (NSSize)size;
@end

@interface NSColor : NSObject
+ (NSColor *)colorWithRed:(CGFloat)red green:(CGFloat)green blue:(CGFloat)blue alpha:(CGFloat)alpha;
+ (NSColor *)colorWithSRGBRed:(CGFloat)red green:(CGFloat)green blue:(CGFloat)blue alpha:(CGFloat)alpha;
+ (NSColor *)colorWithHue:(CGFloat)hue saturation:(CGFloat)sat brightness:(CGFloat)bri alpha:(CGFloat)alpha;
+ (NSColor *)colorWithWhite:(CGFloat)white alpha:(CGFloat)alpha;
+ (NSColor *)blackColor;
+ (NSColor *)whiteColor;
+ (NSColor *)clearColor;
+ (NSColor *)redColor;
+ (NSColor *)greenColor;
+ (NSColor *)blueColor;
+ (NSColor *)systemBlueColor;
+ (NSColor *)systemGreenColor;
+ (NSColor *)systemOrangeColor;
+ (NSColor *)systemPurpleColor;
+ (NSColor *)labelColor;
+ (NSColor *)secondaryLabelColor;
+ (NSColor *)controlAccentColor;
+ (NSColor *)windowBackgroundColor;
- (void)set;
- (void)setFill;
- (void)setStroke;
- (CGColorRef)CGColor;
@end

@interface NSFont : NSObject
+ (NSFont *)systemFontOfSize:(CGFloat)fontSize;
+ (NSFont *)boldSystemFontOfSize:(CGFloat)fontSize;
+ (NSFont *)monospacedSystemFontOfSize:(CGFloat)fontSize weight:(CGFloat)weight;
+ (NSFont *)fontWithName:(NSString *)fontName size:(CGFloat)fontSize;
- (CGFloat)pointSize;
@end

@interface NSGraphicsContext : NSObject
+ (NSGraphicsContext *)currentContext;
- (CGContextRef)CGContext;
@end

@interface NSBezierPath : NSObject
+ (instancetype)bezierPath;
+ (instancetype)bezierPathWithRect:(NSRect)rect;
+ (instancetype)bezierPathWithOvalInRect:(NSRect)rect;
+ (instancetype)bezierPathWithRoundedRect:(NSRect)rect xRadius:(CGFloat)xRadius yRadius:(CGFloat)yRadius;
+ (void)fillRect:(NSRect)rect;
+ (void)strokeRect:(NSRect)rect;
- (void)moveToPoint:(NSPoint)point;
- (void)lineToPoint:(NSPoint)point;
- (void)closePath;
- (void)setLineWidth:(CGFloat)lineWidth;
- (void)fill;
- (void)stroke;
@end

@interface NSMenuItem : NSObject
- (instancetype)initWithTitle:(NSString *)string action:(SEL)selector keyEquivalent:(NSString *)charCode;
+ (NSMenuItem *)separatorItem;
- (void)setSubmenu:(NSMenu *)submenu;
- (void)setTarget:(id)target;
- (void)setAction:(SEL)action;
- (void)setState:(NSControlStateValue)state;
- (void)setTitle:(NSString *)title;
- (NSString *)title;
@end

@interface NSMenu : NSObject
- (instancetype)initWithTitle:(NSString *)title;
- (NSMenuItem *)addItemWithTitle:(NSString *)string action:(SEL)selector keyEquivalent:(NSString *)charCode;
- (void)addItem:(NSMenuItem *)newItem;
@end

@interface NSEvent : NSObject
- (NSPoint)locationInWindow;
- (NSUInteger)type;
- (NSString *)characters;
@end

@interface NSResponder : NSObject
- (void)keyDown:(NSEvent *)event;
- (void)mouseDown:(NSEvent *)event;
@end

@interface NSView : NSResponder
- (instancetype)initWithFrame:(NSRect)frameRect;
- (void)addSubview:(NSView *)view;
- (void)removeFromSuperview;
- (void)setFrame:(NSRect)frame;
- (NSRect)frame;
- (NSRect)bounds;
- (void)setAutoresizingMask:(NSAutoresizingMaskOptions)mask;
- (void)setWantsLayer:(BOOL)wantsLayer;
- (BOOL)wantsLayer;
- (void)setLayer:(CALayer *)layer;
- (CALayer *)layer;
- (void)setNeedsDisplay:(BOOL)flag;
- (void)drawRect:(NSRect)dirtyRect;
- (BOOL)isFlipped;
- (void)setTranslatesAutoresizingMaskIntoConstraints:(BOOL)flag;
- (void)setIdentifier:(NSString *)identifier;
@end

@interface NSControl : NSView
- (void)setTarget:(id)target;
- (void)setAction:(SEL)action;
- (void)setEnabled:(BOOL)enabled;
- (void)setFont:(NSFont *)font;
- (void)setStringValue:(NSString *)stringValue;
- (NSString *)stringValue;
- (void)setIntegerValue:(NSInteger)integerValue;
- (NSInteger)integerValue;
- (void)setDoubleValue:(double)doubleValue;
- (double)doubleValue;
@end

@interface NSButton : NSControl
+ (instancetype)buttonWithTitle:(NSString *)title target:(id)target action:(SEL)action;
+ (instancetype)checkboxWithTitle:(NSString *)title target:(id)target action:(SEL)action;
+ (instancetype)radioButtonWithTitle:(NSString *)title target:(id)target action:(SEL)action;
- (void)setTitle:(NSString *)title;
- (void)setState:(NSControlStateValue)state;
- (NSControlStateValue)state;
- (void)setKeyEquivalent:(NSString *)keyEquivalent;
@end

@interface NSTextField : NSControl
+ (instancetype)labelWithString:(NSString *)stringValue;
+ (instancetype)textFieldWithString:(NSString *)stringValue;
+ (instancetype)wrappingLabelWithString:(NSString *)stringValue;
- (void)setTextColor:(NSColor *)color;
- (void)setBackgroundColor:(NSColor *)color;
- (void)setDrawsBackground:(BOOL)flag;
- (void)setBezeled:(BOOL)flag;
- (void)setEditable:(BOOL)flag;
- (void)setSelectable:(BOOL)flag;
- (void)setPlaceholderString:(NSString *)str;
- (void)setAttributedStringValue:(NSAttributedString *)attrStr;
@end

@interface NSSlider : NSControl
+ (instancetype)sliderWithValue:(double)value minValue:(double)minValue maxValue:(double)maxValue target:(id)target action:(SEL)action;
- (void)setMinValue:(double)minValue;
- (void)setMaxValue:(double)maxValue;
@end

@interface NSSegmentedControl : NSControl
+ (instancetype)segmentedControlWithLabels:(NSArray *)labels trackingMode:(NSUInteger)mode target:(id)target action:(SEL)action;
- (NSInteger)selectedSegment;
- (void)setSelectedSegment:(NSInteger)selectedSegment;
@end

@interface NSProgressIndicator : NSView
- (void)setIndeterminate:(BOOL)flag;
- (void)setMinValue:(double)minValue;
- (void)setMaxValue:(double)maxValue;
- (void)setDoubleValue:(double)doubleValue;
- (void)setStyle:(NSUInteger)style;
- (void)startAnimation:(id)sender;
@end

@interface NSStackView : NSView
+ (instancetype)stackViewWithViews:(NSArray *)views;
- (void)setOrientation:(NSUserInterfaceLayoutOrientation)orientation;
- (void)setSpacing:(CGFloat)spacing;
- (void)addArrangedSubview:(NSView *)view;
@end

@interface NSScrollView : NSView
- (void)setDocumentView:(NSView *)documentView;
- (NSView *)documentView;
- (void)setHasVerticalScroller:(BOOL)flag;
- (void)setHasHorizontalScroller:(BOOL)flag;
@end

@interface NSBox : NSView
- (void)setTitle:(NSString *)title;
- (NSView *)contentView;
@end

@interface NSViewController : NSResponder
- (void)setView:(NSView *)view;
- (NSView *)view;
@end

@interface NSWindow : NSResponder
- (instancetype)initWithContentRect:(NSRect)contentRect
                          styleMask:(NSWindowStyleMask)style
                            backing:(NSBackingStoreType)backingStoreType
                              defer:(BOOL)flag;
- (void)setTitle:(NSString *)title;
- (NSString *)title;
- (void)setContentView:(NSView *)contentView;
- (NSView *)contentView;
- (void)setContentViewController:(NSViewController *)vc;
- (void)setBackgroundColor:(NSColor *)color;
- (void)setDelegate:(id)delegate;
- (void)makeKeyAndOrderFront:(id)sender;
- (void)orderFrontRegardless;
- (void)center;
- (void)close;
@end

@interface NSApplication : NSResponder
+ (NSApplication *)sharedApplication;
- (void)setActivationPolicy:(NSApplicationActivationPolicy)policy;
- (void)activateIgnoringOtherApps:(BOOL)flag;
- (void)setDelegate:(id)delegate;
- (void)setMainMenu:(NSMenu *)menu;
- (void)run;
- (void)stop:(id)sender;
- (void)terminate:(id)sender;
@end

@interface NSScreen : NSObject
+ (NSScreen *)mainScreen;
- (NSRect)frame;
- (CGFloat)backingScaleFactor;
@end

@interface NSImage : NSObject
+ (instancetype)imageWithSize:(NSSize)size flipped:(BOOL)drawingHandlerShouldBeCalledWithFlippedContext drawingHandler:(BOOL (^)(NSRect dstRect))drawingHandler;
- (NSSize)size;
@end

@protocol NSApplicationDelegate <NSObject>
@optional
- (void)applicationDidFinishLaunching:(NSNotification *)notification;
- (void)applicationWillTerminate:(NSNotification *)notification;
- (BOOL)applicationShouldTerminateAfterLastWindowClosed:(NSApplication *)sender;
@end
#endif
#endif
"#;

const HDR_COCOA: &str = r#"#ifndef _OBUNTU_COCOA_H
#define _OBUNTU_COCOA_H
#include <Foundation/Foundation.h>
#include <AppKit/AppKit.h>
#endif
"#;

const HDR_METAL: &str = r#"#ifndef _OBUNTU_METAL_H
#define _OBUNTU_METAL_H
#include <Foundation/Foundation.h>
#include <QuartzCore/QuartzCore.h>

typedef NSUInteger MTLPixelFormat;
enum {
    MTLPixelFormatInvalid        = 0,
    MTLPixelFormatRGBA8Unorm     = 70,
    MTLPixelFormatRGBA8Unorm_sRGB = 71,
    MTLPixelFormatBGRA8Unorm     = 80,
    MTLPixelFormatBGRA8Unorm_sRGB = 81,
    MTLPixelFormatDepth32Float   = 252,
    MTLPixelFormatDepth32Float_Stencil8 = 260
};

typedef NSUInteger MTLLoadAction;
enum {
    MTLLoadActionDontCare = 0,
    MTLLoadActionLoad     = 1,
    MTLLoadActionClear    = 2
};

typedef NSUInteger MTLStoreAction;
enum {
    MTLStoreActionDontCare = 0,
    MTLStoreActionStore    = 1
};

typedef NSUInteger MTLPrimitiveType;
enum {
    MTLPrimitiveTypePoint         = 0,
    MTLPrimitiveTypeLine          = 1,
    MTLPrimitiveTypeLineStrip     = 2,
    MTLPrimitiveTypeTriangle      = 3,
    MTLPrimitiveTypeTriangleStrip = 4
};

typedef NSUInteger MTLResourceOptions;
enum {
    MTLResourceStorageModeShared = 0
};

typedef struct MTLClearColor {
    double red;
    double green;
    double blue;
    double alpha;
} MTLClearColor;

static inline MTLClearColor MTLClearColorMake(double r, double g, double b, double a) {
    MTLClearColor c = { r, g, b, a };
    return c;
}

typedef struct MTLViewport {
    double originX, originY, width, height, znear, zfar;
} MTLViewport;

typedef struct MTLSize {
    NSUInteger width, height, depth;
} MTLSize;

static inline MTLSize MTLSizeMake(NSUInteger w, NSUInteger h, NSUInteger d) {
    MTLSize s = { w, h, d };
    return s;
}

#ifdef __OBJC__
@protocol MTLDevice, MTLCommandQueue, MTLCommandBuffer, MTLRenderCommandEncoder, MTLComputeCommandEncoder;
@protocol MTLLibrary, MTLFunction, MTLBuffer, MTLTexture, MTLRenderPipelineState, MTLComputePipelineState;
@class MTLRenderPipelineDescriptor, MTLRenderPipelineColorAttachmentDescriptor, MTLRenderPipelineColorAttachmentDescriptorArray;
@class MTLRenderPassDescriptor, MTLRenderPassColorAttachmentDescriptor, MTLRenderPassColorAttachmentDescriptorArray;
@class MTLTextureDescriptor, MTLCompileOptions;

#ifdef __cplusplus
extern "C" {
#endif
extern id<MTLDevice> MTLCreateSystemDefaultDevice(void);
#ifdef __cplusplus
}
#endif

@protocol MTLBuffer <NSObject>
- (void *)contents;
- (NSUInteger)length;
@end

@protocol MTLTexture <NSObject>
- (NSUInteger)width;
- (NSUInteger)height;
- (MTLPixelFormat)pixelFormat;
@end

@protocol MTLFunction <NSObject>
- (NSString *)name;
@end

@protocol MTLLibrary <NSObject>
- (id<MTLFunction>)newFunctionWithName:(NSString *)functionName;
- (NSArray *)functionNames;
@end

@protocol MTLRenderPipelineState <NSObject>
- (id<MTLDevice>)device;
@end

@protocol MTLComputePipelineState <NSObject>
- (NSUInteger)maxTotalThreadsPerThreadgroup;
@end

@interface MTLRenderPipelineColorAttachmentDescriptor : NSObject
- (void)setPixelFormat:(MTLPixelFormat)pixelFormat;
- (MTLPixelFormat)pixelFormat;
- (void)setBlendingEnabled:(BOOL)enabled;
- (void)setWriteMask:(NSUInteger)mask;
@end

@interface MTLRenderPipelineColorAttachmentDescriptorArray : NSObject
- (MTLRenderPipelineColorAttachmentDescriptor *)objectAtIndexedSubscript:(NSUInteger)attachmentIndex;
@end

@interface MTLRenderPipelineDescriptor : NSObject
- (void)setVertexFunction:(id<MTLFunction>)func;
- (void)setFragmentFunction:(id<MTLFunction>)func;
- (MTLRenderPipelineColorAttachmentDescriptorArray *)colorAttachments;
- (void)setDepthAttachmentPixelFormat:(MTLPixelFormat)pixelFormat;
@end

@interface MTLRenderPassColorAttachmentDescriptor : NSObject
- (void)setTexture:(id<MTLTexture>)texture;
- (void)setLoadAction:(MTLLoadAction)action;
- (void)setStoreAction:(MTLStoreAction)action;
- (void)setClearColor:(MTLClearColor)clearColor;
@end

@interface MTLRenderPassColorAttachmentDescriptorArray : NSObject
- (MTLRenderPassColorAttachmentDescriptor *)objectAtIndexedSubscript:(NSUInteger)attachmentIndex;
@end

@interface MTLRenderPassDescriptor : NSObject
+ (MTLRenderPassDescriptor *)renderPassDescriptor;
- (MTLRenderPassColorAttachmentDescriptorArray *)colorAttachments;
@end

@interface MTLTextureDescriptor : NSObject
+ (MTLTextureDescriptor *)texture2DDescriptorWithPixelFormat:(MTLPixelFormat)pixelFormat
                                                       width:(NSUInteger)width
                                                      height:(NSUInteger)height
                                                   mipmapped:(BOOL)mipmapped;
@end

@protocol MTLRenderCommandEncoder <NSObject>
- (void)setRenderPipelineState:(id<MTLRenderPipelineState>)pipelineState;
- (void)setViewport:(MTLViewport)viewport;
- (void)setVertexBuffer:(id<MTLBuffer>)buffer offset:(NSUInteger)offset atIndex:(NSUInteger)index;
- (void)setVertexBytes:(const void *)bytes length:(NSUInteger)length atIndex:(NSUInteger)index;
- (void)setFragmentBuffer:(id<MTLBuffer>)buffer offset:(NSUInteger)offset atIndex:(NSUInteger)index;
- (void)setFragmentBytes:(const void *)bytes length:(NSUInteger)length atIndex:(NSUInteger)index;
- (void)setFragmentTexture:(id<MTLTexture>)texture atIndex:(NSUInteger)index;
- (void)drawPrimitives:(MTLPrimitiveType)primitiveType vertexStart:(NSUInteger)vertexStart vertexCount:(NSUInteger)vertexCount;
- (void)drawPrimitives:(MTLPrimitiveType)primitiveType vertexStart:(NSUInteger)vertexStart vertexCount:(NSUInteger)vertexCount instanceCount:(NSUInteger)instanceCount;
- (void)endEncoding;
@end

@protocol MTLComputeCommandEncoder <NSObject>
- (void)setComputePipelineState:(id<MTLComputePipelineState>)state;
- (void)setBuffer:(id<MTLBuffer>)buffer offset:(NSUInteger)offset atIndex:(NSUInteger)index;
- (void)dispatchThreadgroups:(MTLSize)threadgroupsPerGrid threadsPerThreadgroup:(MTLSize)threadsPerThreadgroup;
- (void)endEncoding;
@end

@protocol MTLCommandBuffer <NSObject>
- (id<MTLRenderCommandEncoder>)renderCommandEncoderWithDescriptor:(MTLRenderPassDescriptor *)renderPassDescriptor;
- (id<MTLComputeCommandEncoder>)computeCommandEncoder;
- (void)presentDrawable:(id<CAMetalDrawable>)drawable;
- (void)commit;
- (void)waitUntilCompleted;
@end

@protocol MTLCommandQueue <NSObject>
- (id<MTLCommandBuffer>)commandBuffer;
@end

@protocol MTLDevice <NSObject>
- (NSString *)name;
- (id<MTLCommandQueue>)newCommandQueue;
- (id<MTLLibrary>)newDefaultLibrary;
- (id<MTLLibrary>)newLibraryWithSource:(NSString *)source options:(MTLCompileOptions *)options error:(NSError **)error;
- (id<MTLLibrary>)newLibraryWithFile:(NSString *)filepath error:(NSError **)error;
- (id<MTLBuffer>)newBufferWithLength:(NSUInteger)length options:(MTLResourceOptions)options;
- (id<MTLBuffer>)newBufferWithBytes:(const void *)pointer length:(NSUInteger)length options:(MTLResourceOptions)options;
- (id<MTLTexture>)newTextureWithDescriptor:(MTLTextureDescriptor *)descriptor;
- (id<MTLRenderPipelineState>)newRenderPipelineStateWithDescriptor:(MTLRenderPipelineDescriptor *)descriptor error:(NSError **)error;
- (id<MTLComputePipelineState>)newComputePipelineStateWithFunction:(id<MTLFunction>)computeFunction error:(NSError **)error;
@end
#endif
#endif
"#;

const HDR_METALKIT: &str = r#"#ifndef _OBUNTU_METALKIT_H
#define _OBUNTU_METALKIT_H
#include <AppKit/AppKit.h>
#include <Metal/Metal.h>
#ifdef __OBJC__
@class MTKView;
@protocol MTKViewDelegate <NSObject>
- (void)mtkView:(MTKView *)view drawableSizeWillChange:(CGSize)size;
- (void)drawInMTKView:(MTKView *)view;
@end

@interface MTKView : NSView
- (instancetype)initWithFrame:(CGRect)frameRect device:(id<MTLDevice>)device;
- (void)setDevice:(id<MTLDevice>)device;
- (id<MTLDevice>)device;
- (void)setDelegate:(id<MTKViewDelegate>)delegate;
- (void)setColorPixelFormat:(MTLPixelFormat)pixelFormat;
- (MTLPixelFormat)colorPixelFormat;
- (void)setClearColor:(MTLClearColor)clearColor;
- (MTLRenderPassDescriptor *)currentRenderPassDescriptor;
- (id<CAMetalDrawable>)currentDrawable;
- (void)draw;
@end
#endif
#endif
"#;

const HDR_SECURITY: &str = r#"#ifndef _OBUNTU_SECURITY_H
#define _OBUNTU_SECURITY_H
#include <CoreFoundation/CoreFoundation.h>
#ifdef __cplusplus
extern "C" {
#endif
typedef int32_t OSStatus;
enum { errSecSuccess = 0 };
int SecRandomCopyBytes(const void *rnd, size_t count, void *bytes);
#ifdef __cplusplus
}
#endif
#endif
"#;

const HDR_COREAUDIO: &str = r#"#ifndef _OBUNTU_COREAUDIO_H
#define _OBUNTU_COREAUDIO_H
#include <CoreFoundation/CoreFoundation.h>
typedef uint32_t AudioObjectID;
typedef uint32_t AudioDeviceID;
#endif
"#;

const HDR_AUDIOTOOLBOX: &str = r#"#ifndef _OBUNTU_AUDIOTOOLBOX_H
#define _OBUNTU_AUDIOTOOLBOX_H
#include <CoreAudio/CoreAudio.h>
typedef struct OpaqueAudioQueue *AudioQueueRef;
#endif
"#;

const HDR_AVFOUNDATION: &str = r#"#ifndef _OBUNTU_AVFOUNDATION_H
#define _OBUNTU_AVFOUNDATION_H
#include <Foundation/Foundation.h>
#endif
"#;

const HDR_WEBKIT: &str = r#"#ifndef _OBUNTU_WEBKIT_H
#define _OBUNTU_WEBKIT_H
#include <AppKit/AppKit.h>
#ifdef __OBJC__
@interface WKWebViewConfiguration : NSObject @end
@interface WKWebView : NSView
- (instancetype)initWithFrame:(CGRect)frame configuration:(WKWebViewConfiguration *)configuration;
- (void)loadRequest:(NSURLRequest *)request;
- (void)loadHTMLString:(NSString *)string baseURL:(NSURL *)baseURL;
@end
#endif
#endif
"#;

const SWIFTINTERFACE_FOUNDATION_ARM64: &str = r#"// swift-interface-format-version: 1.0
// swift-compiler-version: Obuntu Apple-Free Clean-Room SDK 14.0
// swift-module-flags: -target arm64-apple-macos14.0 -enable-library-evolution -module-name Foundation
@_exported import Foundation
"#;

const SWIFTINTERFACE_FOUNDATION_X64: &str = r#"// swift-interface-format-version: 1.0
// swift-compiler-version: Obuntu Apple-Free Clean-Room SDK 14.0
// swift-module-flags: -target x86_64-apple-macos14.0 -enable-library-evolution -module-name Foundation
@_exported import Foundation
"#;

const SWIFTINTERFACE_APPKIT_ARM64: &str = r#"// swift-interface-format-version: 1.0
// swift-compiler-version: Obuntu Apple-Free Clean-Room SDK 14.0
// swift-module-flags: -target arm64-apple-macos14.0 -enable-library-evolution -module-name AppKit
@_exported import Foundation
@_exported import AppKit
"#;

const SWIFTINTERFACE_APPKIT_X64: &str = r#"// swift-interface-format-version: 1.0
// swift-compiler-version: Obuntu Apple-Free Clean-Room SDK 14.0
// swift-module-flags: -target x86_64-apple-macos14.0 -enable-library-evolution -module-name AppKit
@_exported import Foundation
@_exported import AppKit
"#;

const SWIFTINTERFACE_METAL_ARM64: &str = r#"// swift-interface-format-version: 1.0
// swift-compiler-version: Obuntu Apple-Free Clean-Room SDK 14.0
// swift-module-flags: -target arm64-apple-macos14.0 -enable-library-evolution -module-name Metal
@_exported import Foundation
@_exported import Metal
"#;

const SWIFTINTERFACE_METAL_X64: &str = r#"// swift-interface-format-version: 1.0
// swift-compiler-version: Obuntu Apple-Free Clean-Room SDK 14.0
// swift-module-flags: -target x86_64-apple-macos14.0 -enable-library-evolution -module-name Metal
@_exported import Foundation
@_exported import Metal
"#;

// ================================================================================================
// Clean-Room C++17 Standard Library Headers (`usr/include/c++/v1/`)
// ================================================================================================

const HDR_CXX_CSTDINT: &str = r#"#pragma once
#include <stdint.h>
namespace std {
using ::int8_t; using ::int16_t; using ::int32_t; using ::int64_t;
using ::uint8_t; using ::uint16_t; using ::uint32_t; using ::uint64_t;
using ::intptr_t; using ::uintptr_t; using ::intmax_t; using ::uintmax_t;
}
"#;

const HDR_CXX_CSTDDEF: &str = r#"#pragma once
#include <stddef.h>
namespace std {
using ::size_t; using ::ptrdiff_t; using nullptr_t = decltype(nullptr);
}
"#;

const HDR_CXX_CMATH: &str = r#"#pragma once
#include <math.h>
namespace std {
using ::sin; using ::cos; using ::tan; using ::asin; using ::acos; using ::atan; using ::atan2;
using ::exp; using ::log; using ::pow; using ::sqrt; using ::fabs; using ::floor; using ::ceil; using ::round;
using ::sinf; using ::cosf; using ::tanf; using ::sqrtf; using ::fabsf; using ::fmin; using ::fmax;
}
"#;

const HDR_CXX_CSTDIO: &str = r#"#pragma once
#include <stdio.h>
namespace std {
using ::FILE; using ::printf; using ::fprintf; using ::snprintf; using ::puts; using ::fopen; using ::fclose; using ::fwrite; using ::fread;
}
"#;

const HDR_CXX_CSTDLIB: &str = r#"#pragma once
#include <stdlib.h>
namespace std {
using ::size_t; using ::malloc; using ::calloc; using ::realloc; using ::free; using ::abort; using ::exit; using ::abs; using ::getenv;
}
"#;

const HDR_CXX_CSTRING: &str = r#"#pragma once
#include <string.h>
namespace std {
using ::size_t; using ::memcpy; using ::memmove; using ::memset; using ::memcmp; using ::strlen; using ::strcmp; using ::strncmp;
}
"#;

const HDR_CXX_NEW: &str = r#"#pragma once
#include <cstddef>
void *operator new(std::size_t size);
void *operator new[](std::size_t size);
void operator delete(void *ptr) noexcept;
void operator delete[](void *ptr) noexcept;
inline void *operator new(std::size_t, void *p) noexcept { return p; }
inline void operator delete(void *, void *) noexcept {}
"#;

const HDR_CXX_TYPE_TRAITS: &str = r#"#pragma once
namespace std {
template <class T, T v> struct integral_constant { static constexpr T value = v; using value_type = T; };
using true_type = integral_constant<bool, true>;
using false_type = integral_constant<bool, false>;
template <class T> struct remove_reference { using type = T; };
template <class T> struct remove_reference<T &> { using type = T; };
template <class T> struct remove_reference<T &&> { using type = T; };
template <class T> using remove_reference_t = typename remove_reference<T>::type;
template <bool B, class T = void> struct enable_if {};
template <class T> struct enable_if<true, T> { using type = T; };
template <bool B, class T = void> using enable_if_t = typename enable_if<B, T>::type;
template <class T, class U> struct is_same : false_type {};
template <class T> struct is_same<T, T> : true_type {};
template <class T, class U> inline constexpr bool is_same_v = is_same<T, U>::value;
}
"#;

const HDR_CXX_UTILITY: &str = r#"#pragma once
#include <type_traits>
namespace std {
template <class T> constexpr remove_reference_t<T> &&move(T &&t) noexcept {
    return static_cast<remove_reference_t<T> &&>(t);
}
template <class T> constexpr T &&forward(remove_reference_t<T> &t) noexcept {
    return static_cast<T &&>(t);
}
template <class T> void swap(T &a, T &b) noexcept {
    T tmp = move(a); a = move(b); b = move(tmp);
}
template <class T1, class T2> struct pair {
    T1 first; T2 second;
    constexpr pair() : first(), second() {}
    constexpr pair(const T1 &a, const T2 &b) : first(a), second(b) {}
};
template <class T1, class T2> constexpr pair<T1, T2> make_pair(T1 a, T2 b) { return pair<T1, T2>(move(a), move(b)); }
}
"#;

const HDR_CXX_ALGORITHM: &str = r#"#pragma once
#include <utility>
namespace std {
template <class T> constexpr const T &min(const T &a, const T &b) { return (b < a) ? b : a; }
template <class T> constexpr const T &max(const T &a, const T &b) { return (a < b) ? b : a; }
template <class T> constexpr const T &clamp(const T &v, const T &lo, const T &hi) {
    return v < lo ? lo : (hi < v ? hi : v);
}
}
"#;

const HDR_CXX_ARRAY: &str = r#"#pragma once
#include <cstddef>
namespace std {
template <class T, size_t N> struct array {
    T _elems[N];
    constexpr size_t size() const noexcept { return N; }
    constexpr T *data() noexcept { return _elems; }
    constexpr const T *data() const noexcept { return _elems; }
    constexpr T &operator[](size_t i) noexcept { return _elems[i]; }
    constexpr const T &operator[](size_t i) const noexcept { return _elems[i]; }
    constexpr T *begin() noexcept { return _elems; }
    constexpr T *end() noexcept { return _elems + N; }
    constexpr const T *begin() const noexcept { return _elems; }
    constexpr const T *end() const noexcept { return _elems + N; }
};
}
"#;

const HDR_CXX_VECTOR: &str = r#"#pragma once
#include <cstddef>
#include <cstdlib>
#include <new>
#include <utility>
namespace std {
template <class T> class vector {
    T *_data = nullptr;
    size_t _len = 0;
    size_t _cap = 0;
public:
    vector() = default;
    ~vector() { clear(); std::free(_data); }
    vector(const vector &) = delete;
    vector &operator=(const vector &) = delete;
    vector(vector &&o) noexcept : _data(o._data), _len(o._len), _cap(o._cap) { o._data = nullptr; o._len = o._cap = 0; }
    size_t size() const noexcept { return _len; }
    bool empty() const noexcept { return _len == 0; }
    T *data() noexcept { return _data; }
    const T *data() const noexcept { return _data; }
    T &operator[](size_t i) noexcept { return _data[i]; }
    const T &operator[](size_t i) const noexcept { return _data[i]; }
    T *begin() noexcept { return _data; }
    T *end() noexcept { return _data + _len; }
    const T *begin() const noexcept { return _data; }
    const T *end() const noexcept { return _data + _len; }
    void reserve(size_t n) {
        if (n <= _cap) return;
        T *nb = static_cast<T *>(std::malloc(n * sizeof(T)));
        for (size_t i = 0; i < _len; ++i) { new (nb + i) T(std::move(_data[i])); _data[i].~T(); }
        std::free(_data); _data = nb; _cap = n;
    }
    void push_back(const T &v) { if (_len == _cap) reserve(_cap ? _cap * 2 : 8); new (_data + _len++) T(v); }
    void push_back(T &&v) { if (_len == _cap) reserve(_cap ? _cap * 2 : 8); new (_data + _len++) T(std::move(v)); }
    void clear() noexcept { for (size_t i = 0; i < _len; ++i) _data[i].~T(); _len = 0; }
};
}
"#;

const HDR_CXX_STRING: &str = r#"#pragma once
#include <cstddef>
#include <cstdlib>
#include <cstring>
namespace std {
class string {
    char *_buf = nullptr;
    size_t _len = 0;
    void assign_raw(const char *s, size_t n) {
        std::free(_buf);
        _buf = static_cast<char *>(std::malloc(n + 1));
        if (n) std::memcpy(_buf, s, n);
        _buf[n] = '\0';
        _len = n;
    }
public:
    string() { assign_raw("", 0); }
    string(const char *s) { assign_raw(s ? s : "", s ? std::strlen(s) : 0); }
    string(const string &o) { assign_raw(o._buf, o._len); }
    string(string &&o) noexcept : _buf(o._buf), _len(o._len) { o._buf = nullptr; o._len = 0; }
    ~string() { std::free(_buf); }
    string &operator=(const string &o) { if (this != &o) assign_raw(o._buf, o._len); return *this; }
    const char *c_str() const noexcept { return _buf ? _buf : ""; }
    size_t size() const noexcept { return _len; }
    bool empty() const noexcept { return _len == 0; }
    void append(const char *s) {
        if (!s) return;
        size_t add = std::strlen(s);
        char *nb = static_cast<char *>(std::malloc(_len + add + 1));
        if (_len) std::memcpy(nb, _buf, _len);
        std::memcpy(nb + _len, s, add + 1);
        std::free(_buf); _buf = nb; _len += add;
    }
};
}
"#;

const HDR_IMAGEIO: &str = r#"#ifndef _OBUNTU_IMAGEIO_H
#define _OBUNTU_IMAGEIO_H
#include <CoreFoundation/CoreFoundation.h>
#include <CoreGraphics/CoreGraphics.h>
typedef const struct __CGImageSource *CGImageSourceRef;
typedef struct __CGImageDestination *CGImageDestinationRef;
#ifdef __cplusplus
extern "C" {
#endif
CGImageSourceRef CGImageSourceCreateWithData(CFDataRef data, CFDictionaryRef options);
CGImageSourceRef CGImageSourceCreateWithURL(CFURLRef url, CFDictionaryRef options);
size_t CGImageSourceGetCount(CGImageSourceRef isrc);
CGImageRef CGImageSourceCreateImageAtIndex(CGImageSourceRef isrc, size_t index, CFDictionaryRef options);
CFDictionaryRef CGImageSourceCopyPropertiesAtIndex(CGImageSourceRef isrc, size_t index, CFDictionaryRef options);
CGImageDestinationRef CGImageDestinationCreateWithData(CFMutableDataRef data, CFStringRef type, size_t count, CFDictionaryRef options);
void CGImageDestinationAddImage(CGImageDestinationRef idst, CGImageRef image, CFDictionaryRef properties);
bool CGImageDestinationFinalize(CGImageDestinationRef idst);
#ifdef __cplusplus
}
#endif
#endif
"#;

const HDR_COREVIDEO: &str = r#"#ifndef _OBUNTU_COREVIDEO_H
#define _OBUNTU_COREVIDEO_H
#include <stdint.h>
#include <stddef.h>
#include <CoreFoundation/CoreFoundation.h>
typedef int32_t CVReturn;
typedef uint32_t CVOptionFlags;
typedef uint64_t CVPixelBufferLockFlags;
typedef struct __CVBuffer *CVBufferRef;
typedef CVBufferRef CVImageBufferRef;
typedef CVImageBufferRef CVPixelBufferRef;
enum { kCVReturnSuccess = 0, kCVPixelFormatType_32BGRA = 0x42475241, kCVPixelFormatType_32RGBA = 0x52474241 };
#ifdef __cplusplus
extern "C" {
#endif
CVReturn CVPixelBufferCreate(CFAllocatorRef alloc, size_t width, size_t height, uint32_t pixelFormatType, CFDictionaryRef attrs, CVPixelBufferRef *outBuf);
CVReturn CVPixelBufferLockBaseAddress(CVPixelBufferRef buf, CVPixelBufferLockFlags flags);
CVReturn CVPixelBufferUnlockBaseAddress(CVPixelBufferRef buf, CVPixelBufferLockFlags flags);
void *CVPixelBufferGetBaseAddress(CVPixelBufferRef buf);
size_t CVPixelBufferGetWidth(CVPixelBufferRef buf);
size_t CVPixelBufferGetHeight(CVPixelBufferRef buf);
size_t CVPixelBufferGetBytesPerRow(CVPixelBufferRef buf);
void CVPixelBufferRelease(CVPixelBufferRef buf);
#ifdef __cplusplus
}
#endif
#endif
"#;

const HDR_COREMEDIA: &str = r#"#ifndef _OBUNTU_COREMEDIA_H
#define _OBUNTU_COREMEDIA_H
#include <stdint.h>
#include <CoreFoundation/CoreFoundation.h>
typedef int64_t CMTimeValue;
typedef int32_t CMTimeScale;
typedef uint32_t CMTimeFlags;
typedef int64_t CMTimeEpoch;
typedef struct { CMTimeValue value; CMTimeScale timescale; CMTimeFlags flags; CMTimeEpoch epoch; } CMTime;
typedef struct { CMTime start; CMTime duration; } CMTimeRange;
typedef struct opaqueCMSampleBuffer *CMSampleBufferRef;
typedef struct opaqueCMFormatDescription *CMFormatDescriptionRef;
#ifdef __cplusplus
extern "C" {
#endif
CMTime CMTimeMake(int64_t value, int32_t timescale);
CMTime CMTimeMakeWithSeconds(double seconds, int32_t preferredTimescale);
double CMTimeGetSeconds(CMTime time);
CMTime CMTimeAdd(CMTime lhs, CMTime rhs);
CMTime CMTimeSubtract(CMTime lhs, CMTime rhs);
int32_t CMTimeCompare(CMTime time1, CMTime time2);
#ifdef __cplusplus
}
#endif
#endif
"#;

const HDR_ACCELERATE: &str = r#"#ifndef _OBUNTU_ACCELERATE_H
#define _OBUNTU_ACCELERATE_H
#include <stddef.h>
#include <stdint.h>
typedef long vDSP_Stride;
typedef unsigned long vDSP_Length;
#ifdef __cplusplus
extern "C" {
#endif
void vDSP_vadd(const float *A, vDSP_Stride IA, const float *B, vDSP_Stride IB, float *C, vDSP_Stride IC, vDSP_Length N);
void vDSP_vmul(const float *A, vDSP_Stride IA, const float *B, vDSP_Stride IB, float *C, vDSP_Stride IC, vDSP_Length N);
void vDSP_dotpr(const float *A, vDSP_Stride IA, const float *B, vDSP_Stride IB, float *C, vDSP_Length N);
void vDSP_meanv(const float *A, vDSP_Stride IA, float *C, vDSP_Length N);
void vDSP_rmsqv(const float *A, vDSP_Stride IA, float *C, vDSP_Length N);
void vDSP_vsmul(const float *A, vDSP_Stride IA, const float *B, float *C, vDSP_Stride IC, vDSP_Length N);
#ifdef __cplusplus
}
#endif
#endif
"#;
