/* Loaded into the shells that Mac apps start, and what those start: a Mac program is run with the
 * engine there too, as Linux cannot run it by itself. All else is as it was. Nothing is allocated,
 * as this runs between vfork and exec. */
#define _GNU_SOURCE
#include <alloca.h>
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <spawn.h>
#include <stdarg.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

extern char **environ;
#define NEXT(name) ((__typeof__(&name))dlsym(RTLD_NEXT, #name))

static int is_mac(const char *path) {
    unsigned char h[8];
    int before = errno, fd = open(path, O_RDONLY | O_CLOEXEC);
    long n = fd < 0 ? 0 : read(fd, h, sizeof h);
    if (fd >= 0) close(fd);
    errno = before;
    if (n != sizeof h) return 0;
    if (h[0] == 0xcf && h[1] == 0xfa && h[2] == 0xed && h[3] == 0xfe) return 1;
    /* One for several processors begins as Java's classes do, but those have a version of 45 or more here. */
    return h[0] == 0xca && h[1] == 0xfe && h[2] == 0xba && h[3] == 0xbe && !h[4] && !h[5] && !h[6] && h[7] < 32;
}
static size_t count(char *const *v) {
    size_t n = 0;
    while (v && v[n]) n++;
    return n;
}
/* The engine and what comes before the program's own arguments. */
#define BEFORE 6
static void fill(char **to, const char *engine, const char *path, char *const *argv) {
    size_t n = count(argv), i;
    to[0] = (char *)engine; to[1] = "exec"; to[2] = (char *)path; to[3] = "--arch"; to[4] = "auto"; to[5] = "--";
    for (i = 1; i < n; i++) to[BEFORE + i - 1] = argv[i];
    to[BEFORE + (n ? n - 1 : 0)] = 0;
}
#define ROOM(argv) alloca((count(argv) + BEFORE + 1) * sizeof(char *))
static const char *engine(void) { return getenv("OBUNTU_MAC_ENGINE"); }

/* Where a program named without a folder is; `to` has room for PATH_MAX. */
static const char *in_path(const char *name, char *to) {
    const char *p = getenv("PATH");
    size_t n = strlen(name);
    if (strchr(name, '/')) return name;
    for (p = p ? p : "/usr/bin:/bin"; *p;) {
        const char *e = strchrnul(p, ':');
        size_t d = e - p;
        if (d + n + 2 <= PATH_MAX) {
            memcpy(to, p, d);
            to[d] = '/';
            memcpy(to + d + 1, name, n + 1);
            if (d && !access(to, X_OK)) return to;
        }
        p = *e ? e + 1 : e;
    }
    return 0;
}

int execve(const char *path, char *const argv[], char *const env[]) {
    if (path && engine() && is_mac(path)) {
        char **all = ROOM(argv);
        fill(all, engine(), path, argv);
        return NEXT(execve)(all[0], all, env);
    }
    return NEXT(execve)(path, argv, env);
}
int execv(const char *path, char *const argv[]) { return execve(path, argv, environ); }
int execvpe(const char *name, char *const argv[], char *const env[]) {
    char at[PATH_MAX];
    const char *path = name ? in_path(name, at) : 0;
    if (path && engine() && is_mac(path)) return execve(path, argv, env);
    return NEXT(execvpe)(name, argv, env);
}
int execvp(const char *name, char *const argv[]) { return execvpe(name, argv, environ); }

#define GATHER(argv, first, last) \
    size_t n = 1; \
    va_list l; \
    va_start(l, first); \
    while (va_arg(l, char *)) n++; \
    va_end(l); \
    char **argv = alloca((n + 1) * sizeof(char *)); \
    va_start(l, first); \
    argv[0] = (char *)first; \
    for (size_t i = 1; i <= n; i++) argv[i] = va_arg(l, char *); \
    last; \
    va_end(l)
int execl(const char *path, const char *arg, ...) {
    GATHER(argv, arg, (void)0);
    return execve(path, argv, environ);
}
int execlp(const char *name, const char *arg, ...) {
    GATHER(argv, arg, (void)0);
    return execvpe(name, argv, environ);
}
int execle(const char *path, const char *arg, ...) {
    char **env;
    GATHER(argv, arg, env = va_arg(l, char **));
    return execve(path, argv, env);
}

int posix_spawn(pid_t *pid, const char *path, const posix_spawn_file_actions_t *files, const posix_spawnattr_t *how, char *const argv[], char *const env[]) {
    if (path && engine() && is_mac(path)) {
        char **all = ROOM(argv);
        fill(all, engine(), path, argv);
        return NEXT(posix_spawn)(pid, all[0], files, how, all, env);
    }
    return NEXT(posix_spawn)(pid, path, files, how, argv, env);
}
int posix_spawnp(pid_t *pid, const char *name, const posix_spawn_file_actions_t *files, const posix_spawnattr_t *how, char *const argv[], char *const env[]) {
    char at[PATH_MAX];
    const char *path = name ? in_path(name, at) : 0;
    if (path && engine() && is_mac(path)) return posix_spawn(pid, path, files, how, argv, env);
    return NEXT(posix_spawnp)(pid, name, files, how, argv, env);
}
