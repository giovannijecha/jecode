#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <sys/syscall.h>
#include <sys/wait.h>

/* Debian 10 headers predate this syscall on the native x86-64 ABI. */
#if !defined(SYS_pidfd_send_signal) && defined(__x86_64__) && !defined(__ILP32__)
#define SYS_pidfd_send_signal 424
#endif
#include <unistd.h>

#include "linux_session.h"

/* This adapter uses libc directly; no command shell or utilities are needed. */
static int executable(const char *path) {
    struct stat metadata;
    return faccessat(AT_FDCWD, path, X_OK, AT_EACCESS) == 0 &&
           stat(path, &metadata) == 0 && S_ISREG(metadata.st_mode);
}

static char *resolve(const char *program) {
    if (strchr(program, '/')) return executable(program) ? strdup(program) : NULL;
    const char *path = getenv("PATH");
    if (!path) path = "/usr/bin:/bin";
    char *paths = strdup(path);
    if (!paths) return NULL;
    char *entry = paths;
    for (;;) {
        char *end = strchr(entry, ':');
        if (end) *end = 0;
        size_t size = strlen(entry) + strlen(program) + 3;
        char *candidate = malloc(size);
        if (!candidate) { free(paths); return NULL; }
        snprintf(candidate, size, "%s/%s", *entry ? entry : ".", program);
        if (executable(candidate)) {
            free(paths);
            return candidate;
        }
        free(candidate);
        if (!end) break;
        entry = end + 1;
    }
    free(paths);
    return NULL;
}

/* The named FIFO belongs to the owner, but reopening it as /dev/stdin can
   block after its writer closes. Forward it into an anonymous pipe instead. */
static void relay_input(int source, int output) {
    close(STDIN_FILENO);  /* Do not keep the owner's control channel open. */
    close(STDOUT_FILENO); /* Do not keep the target's capture pipes open. */
    close(STDERR_FILENO);
    char bytes[8192];
    for (;;) {
        ssize_t count = read(source, bytes, sizeof bytes);
        if (count < 0 && errno == EINTR) continue;
        if (count <= 0) break;
        for (ssize_t sent = 0; sent < count;) {
            ssize_t part = write(output, bytes + sent, (size_t)(count - sent));
            if (part < 0 && errno == EINTR) continue;
            if (part <= 0) _exit(0);
            sent += part;
        }
    }
    close(source);
    close(output);
    _exit(0);
}

/* Without process descriptors, as before Linux 5.1 or under a seccomp filter,
   the reserved session ID still bounds the PID check, as in the PTY sweep. */
static int stop_session_member(pid_t session, pid_t pid) {
    if (getsid(pid) != session) return 0;
    return kill(pid, SIGKILL);
}

/* A proc directory identifies this process even if the numeric PID is reused. */
static int stop_pinned_member(pid_t session, pid_t pid) {
#ifdef SYS_pidfd_send_signal
    char path[64];
    int n = snprintf(path, sizeof(path), "/proc/%ld", (long)pid);
    if (n < 0 || n >= (int)sizeof(path)) { errno = EINVAL; return -1; }
    int member = open(path, O_RDONLY | O_DIRECTORY | O_CLOEXEC);
    if (member < 0) {
        if (errno == ENOENT) errno = ESRCH;
        return -1;
    }
    int result = 0;
    if (getsid(pid) == session)
        result = (int)syscall(SYS_pidfd_send_signal, member, SIGKILL, NULL, 0);
    int cause = errno;
    close(member);
    if (result < 0 && (cause == ENOSYS || cause == EPERM))
        return stop_session_member(session, pid);
    errno = cause;
    return result;
#else
    return stop_session_member(session, pid);
#endif
}

static void stop_owned_session(pid_t session) {
    /* This watcher lives in another group in the same private session. */
    (void)kill(-session, SIGKILL);
    for (int pass = 0; pass < 8; ++pass) {
        int active;
        if (sweep_linux_session(session, getpid(), &active, stop_pinned_member) == 0 &&
            !active) return;
        struct timespec pause = { 0, 20 * 1000 * 1000 };
        while (nanosleep(&pause, &pause) < 0 && errno == EINTR) {}
    }
}

/* Reap the starter before exec so waitpid(-1) in the target cannot wait
   for a session worker. Workers stay in the private session.
   Returns 0 in the worker, 1 in the launcher, and -1 on failure. */
static int fork_session_worker(int separate_group) {
    pid_t starter = fork();
    if (starter < 0) return -1;
    if (starter == 0) {
        /* Put the watcher outside the target's group before it starts. */
        if (separate_group && setpgid(0, 0) < 0) _exit(125);
        pid_t worker = fork();
        if (worker == 0) return 0;
        _exit(worker < 0 ? 125 : 0);
    }
    int status;
    pid_t reaped;
    do { reaped = waitpid(starter, &status, 0); } while (reaped < 0 && errno == EINTR);
    return reaped == starter && WIFEXITED(status) && WEXITSTATUS(status) == 0 ? 1 : -1;
}

static int guard(const char *input, char **argv) {
    char *program = resolve(argv[0]);
    if (!program) return 127;
    if (setsid() < 0) {
        fprintf(stderr, "Could not create a private process session: %s\n", strerror(errno));
        free(program);
        return 125;
    }
    pid_t group = getpgrp();
    int guardian = fork_session_worker(1);
    if (guardian < 0) { free(program); return 125; }
    if (guardian == 0) {
        int null = open("/dev/null", O_WRONLY);
        if (null < 0 || dup2(null, STDOUT_FILENO) < 0 || dup2(null, STDERR_FILENO) < 0) _exit(125);
        if (null > STDERR_FILENO) close(null);
        char byte;
        ssize_t request;
        do { request = read(STDIN_FILENO, &byte, 1); } while (request < 0 && errno == EINTR);
        if (strcmp(input, "/dev/null")) {
            (void)unlink(input);
            char *folder = strdup(input);
            if (folder) {
                char *slash = strrchr(folder, '/');
                if (slash) { *slash = 0; (void)rmdir(folder); }
                free(folder);
            }
        }
        stop_owned_session(group);
        /* Keep the session ID reserved until the owner releases the pipe. */
        if (request > 0) {
            do { request = read(STDIN_FILENO, &byte, 1); }
            while (request > 0 || (request < 0 && errno == EINTR));
        }
        _exit(0);
    }
    int source = open(input, O_RDONLY);
    if (source < 0) { free(program); return 125; }
    if (strcmp(input, "/dev/null")) {
        int data[2];
        if (pipe(data) < 0) { close(source); free(program); return 125; }
        int relay = fork_session_worker(0);
        if (relay < 0) { close(data[0]); close(data[1]); close(source); free(program); return 125; }
        if (relay == 0) { close(data[0]); relay_input(source, data[1]); }
        close(source);
        close(data[1]);
        source = data[0];
    }
    if (dup2(source, STDIN_FILENO) < 0) { close(source); free(program); return 125; }
    if (source > STDERR_FILENO) close(source);
    if (write(STDOUT_FILENO, "READY\n", 6) != 6) { free(program); return 125; }
    execv(program, argv);
    int failure = errno;
    free(program);
    return failure == ENOENT ? 127 : 126;
}

int main(int argc, char **argv) {
    if (argc == 3 && !strcmp(argv[1], "lookup")) {
        char *path = resolve(argv[2]);
        if (!path) return 1;
        int written = fputs(path, stdout);
        free(path);
        return written < 0 ? 2 : 0;
    }
    if (argc == 2 && !strcmp(argv[1], "uid")) {
        return printf("%lu\n", (unsigned long)geteuid()) < 0 ? 1 : 0;
    }
    if (argc >= 4 && !strcmp(argv[1], "guard")) return guard(argv[2], &argv[3]);
    if (argc == 3 && !strcmp(argv[1], "fifo")) return mkfifo(argv[2], 0600) < 0 ? 1 : 0;
    if (argc == 3 && !strcmp(argv[1], "kill-group")) {
        char *end;
        long group = strtol(argv[2], &end, 10);
        if (*end || group <= 1 || group > INT_MAX) return 2;
        return kill(-(pid_t)group, SIGKILL) == 0 || errno == ESRCH ? 0 : 1;
    }
    return 2;
}
