#ifdef __linux__
#define _GNU_SOURCE /* O_PATH and syscall(), for Landlock. */
#else
#define _POSIX_C_SOURCE 200809L
#endif
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/file.h>
#include <time.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <sys/wait.h>
#ifdef __linux__
#include <sys/syscall.h>

/* Debian 10 headers predate this syscall on the native x86-64 ABI. */
#if !defined(SYS_pidfd_send_signal) && defined(__x86_64__) && !defined(__ILP32__)
#define SYS_pidfd_send_signal 424
#endif
#endif
#include <unistd.h>

#ifdef __linux__
#include "linux_session.h"
#endif
#include "process_confine.h"

extern char **environ;

/* With a controlling terminal a confined command could type into Jecode or the
   user's shell through TIOCSTI. Only this process and its future children let go
   of the terminal; a Linux helper that already leads its own session has none. */
static int leave_terminal(void) {
    int terminal = open("/dev/tty", O_RDWR | O_NOCTTY | O_CLOEXEC);
    if (terminal < 0) return 0;
    int result = ioctl(terminal, TIOCNOTTY);
    close(terminal);
    if (result < 0) fprintf(stderr, "Could not leave the controlling terminal: %s", strerror(errno));
    return result;
}

/* The dynamic loader acts on its variables before main, outside the policy. They
   reach this helper under another name and take effect only for the command. */
static int restore_deferred(void) {
    size_t length = strlen(CONFINE_DEFERRED);
    for (char **entry = environ; *entry;) {
        if (strncmp(*entry, CONFINE_DEFERRED, length)) { entry++; continue; }
        char *carried = strdup(*entry), *value = carried ? strchr(carried, '=') : NULL;
        if (!value) { free(carried); return -1; }
        *value++ = 0;
        int failed = setenv(carried + length, value, 1) < 0 || unsetenv(carried) < 0;
        free(carried);
        if (failed) return -1;
        entry = environ; /* Both calls can move the array. */
    }
    return 0;
}

/* This adapter uses libc directly; no command shell or utilities are needed. */
static char *resolve(const char *program) {
    if (strchr(program, '/')) return strdup(program);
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
        struct stat metadata;
        if (access(candidate, X_OK) == 0 && stat(candidate, &metadata) == 0 && S_ISREG(metadata.st_mode)) {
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

#ifdef __linux__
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
#endif

static int guard(const char *input, char **argv) {
    char *program = resolve(argv[0]);
    struct stat metadata;
    if (!program || stat(program, &metadata) < 0 || !S_ISREG(metadata.st_mode) || access(program, X_OK) < 0) {
        free(program);
        return 127;
    }
#ifdef __linux__
    if (setsid() < 0) {
        fprintf(stderr, "Could not create a private process session: %s\n", strerror(errno));
        free(program);
        return 125;
    }
#endif
    pid_t group = getpgrp();
    pid_t guardian = fork();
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
#ifdef __linux__
        stop_owned_session(group);
        /* Keep the session ID reserved until the owner releases the pipe. */
        if (request > 0) {
            do { request = read(STDIN_FILENO, &byte, 1); }
            while (request > 0 || (request < 0 && errno == EINTR));
        }
#else
        (void)kill(-group, SIGKILL);
#endif
        _exit(0);
    }
#ifdef __linux__
    if (setpgid(guardian, guardian) < 0) { free(program); return 125; }
#endif
    int source = open(input, O_RDONLY);
    if (source < 0) { free(program); return 125; }
    if (strcmp(input, "/dev/null")) {
        int data[2];
        if (pipe(data) < 0) { close(source); free(program); return 125; }
        pid_t relay = fork();
        if (relay < 0) { close(data[0]); close(data[1]); close(source); free(program); return 125; }
        if (relay == 0) { close(data[0]); relay_input(source, data[1]); }
        close(source);
        close(data[1]);
        source = data[0];
    }
    if (dup2(source, STDIN_FILENO) < 0) { close(source); free(program); return 125; }
    if (source > STDERR_FILENO) close(source);
    /* The guardian above stays outside: it must still clean up and signal the group. */
    char *policy = getenv(CONFINE_MARKER);
    int confined = policy != NULL;
    if (confined) {
        policy = strdup(policy);
        unsetenv(CONFINE_MARKER);
        if (!policy || leave_terminal() < 0 || confine(policy) < 0 || restore_deferred() < 0) {
            /* Reported to the owner in place of READY; the target never starts. */
            if (write(STDOUT_FILENO, "NOBOX\n", 6) != 6) {}
            free(program);
            return 125;
        }
        free(policy);
    }
    if (write(STDOUT_FILENO, "READY\n", 6) != 6) { free(program); return 125; }
    execv(program, argv);
    int failure = errno;
    if (confined && (failure == EACCES || failure == EPERM)) {
        fprintf(stderr, "%s: outside what Workspace confinement allows to run\n", program);
    }
    free(program);
    return failure == ENOENT ? 127 : 126;
}

#ifdef __linux__
/* Counts session members for the sweep without signalling them. */
static int count_member(pid_t session, pid_t pid) {
    (void)session;
    (void)pid;
    return 0;
}
#endif

/* Runs in the watcher until the launch group is gone. */
static void watch(int fd, const struct stat *record, pid_t group) {
    if (setpgid(0, 0) < 0) _exit(125);
    if (chdir("/") < 0) _exit(125);
    for (;;) {
        struct stat current;
        int stop = fstat(fd, &current) < 0 || current.st_size != record->st_size || !current.st_nlink;
        if (stop) {
#ifdef __linux__
            stop_owned_session(group);
#else
            (void)kill(-group, SIGKILL);
#endif
        }
        if (stop || (kill(-group, 0) < 0 && errno == ESRCH)) {
#ifdef __linux__
            int active;
            if (sweep_linux_session(group, getpid(), &active, count_member) == 0 && !active)
#else
            if (kill(-group, 0) < 0 && errno == ESRCH)
#endif
                _exit(0);
        }
        struct timespec delay = { 0, 100000000 };
        nanosleep(&delay, NULL);
    }
}

/* A watcher in a separate group keeps the private session ID reserved even
   if the launcher exits, and holds the record's lock until the group is gone.
   Only the watcher ever signals the application. It is forked twice so it is
   never the application's child: a program that reaps every child before it
   exits must not wait on its own guardian. */
static int watch_launch(const char *path, int status) {
    struct stat record;
    int fd = open(path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW);
    if (fd < 0) return -1;
    int failure = 0;
    if (fstat(fd, &record) < 0) failure = errno;
    else if (!S_ISREG(record.st_mode)) failure = EINVAL;
    else if (flock(fd, LOCK_EX) < 0) failure = errno;
    if (failure) {
        close(fd);
        errno = failure;
        return -1;
    }
    pid_t group = getpid();
    pid_t middle = fork();
    if (middle < 0) {
        int cause = errno;
        close(fd);
        errno = cause;
        return -1;
    }
    if (middle == 0) {
        close(status);
        pid_t watcher = fork();
        if (watcher < 0) _exit(125);
        if (watcher == 0) watch(fd, &record, group);
        _exit(setpgid(watcher, watcher) < 0 ? 125 : 0);
    }
    close(fd);
    int result;
    while (waitpid(middle, &result, 0) < 0) {
        if (errno != EINTR) return -1;
    }
    if (!WIFEXITED(result) || WEXITSTATUS(result) != 0) {
        errno = ECHILD;
        return -1;
    }
    return 0;
}

/* A persistent launch: the application leads a new session, so neither Jecode's
   process group nor its terminal reaches it, and reads and writes the null
   device. Standard output is the owner's status pipe: a failure is written to a
   close-on-exec copy, so a successful exec reaches the owner as end of file. */
static int launch(const char *record, char **argv) {
    char *program = resolve(argv[0]);
    struct stat metadata;
    if (!program || stat(program, &metadata) < 0 || !S_ISREG(metadata.st_mode) || access(program, X_OK) < 0) {
        printf("%s: executable not found\n", argv[0]);
        free(program);
        return 127;
    }
    int status = fcntl(STDOUT_FILENO, F_DUPFD_CLOEXEC, 3);
    int null = open("/dev/null", O_RDWR);
    if (status < 0 || null < 0 || setsid() < 0) {
        printf("could not detach the application: %s\n", strerror(errno));
        free(program);
        return 125;
    }
    for (int stream = STDIN_FILENO; stream <= STDERR_FILENO; stream++) {
        if (dup2(null, stream) < 0) {
            dprintf(status, "could not redirect the application's streams: %s\n", strerror(errno));
            return 125;
        }
    }
    if (null > STDERR_FILENO) close(null);
    if (watch_launch(record, status) < 0) {
        dprintf(status, "could not register persistent guardian: %s\n", strerror(errno));
        return 125;
    }
    execv(program, argv);
    dprintf(status, "%s: %s\n", program, strerror(errno));
    free(program);
    return 126;
}

int main(int argc, char **argv) {
    if (argc == 2 && !strcmp(argv[1], "uid")) {
        return printf("%lu\n", (unsigned long)geteuid()) < 0 ? 1 : 0;
    }
    if (argc >= 4 && !strcmp(argv[1], "guard")) return guard(argv[2], &argv[3]);
    if (argc >= 4 && !strcmp(argv[1], "launch")) return launch(argv[2], &argv[3]);
    if (argc == 3 && !strcmp(argv[1], "fifo")) return mkfifo(argv[2], 0600) < 0 ? 1 : 0;
    if (argc == 3 && !strcmp(argv[1], "kill-group")) {
        char *end;
        long group = strtol(argv[2], &end, 10);
        if (*end || group <= 1 || group > INT_MAX) return 2;
        return kill(-(pid_t)group, SIGKILL) == 0 || errno == ESRCH ? 0 : 1;
    }
    return 2;
}
