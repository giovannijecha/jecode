/* The caller keeps the session ID reserved until the sweep ends. */
#include <dirent.h>

static int sweep_linux_session(pid_t leader, pid_t excluded, int *active,
                               int (*stop_member)(pid_t, pid_t)) {
    DIR *entries = opendir("/proc");
    if (!entries) return -1;
    *active = 0;
    int failure = 0;
    struct dirent *entry;
    while ((entry = readdir(entries))) {
        char *end;
        long number = strtol(entry->d_name, &end, 10);
        if (*end || number <= 0 || number > INT_MAX || number == excluded)
            continue;
        pid_t pid = (pid_t)number;
        if (getsid(pid) != leader) continue;
        char path[64], line[4096];
        if (snprintf(path, sizeof(path), "/proc/%ld/stat", number) >=
            (int)sizeof(path)) continue;
        FILE *stat = fopen(path, "r");
        if (!stat) {
            if (errno != ENOENT && errno != ESRCH) failure = 1;
            continue;
        }
        errno = 0;
        int got = fgets(line, sizeof(line), stat) != NULL;
        char *command_end = got ? strrchr(line, ')') : NULL;
        int zombie = command_end && command_end[1] == ' ' && command_end[2] == 'Z';
        /* A member reaped between open and read is gone, as when open fails. */
        int gone = !got && (errno == ENOENT || errno == ESRCH);
        if (ferror(stat) && !gone) failure = 1;
        fclose(stat);
        if (zombie || gone || getsid(pid) != leader) continue;
        ++*active;
        if (stop_member(leader, pid) < 0 && errno != ESRCH) failure = 1;
    }
    if (closedir(entries) < 0) failure = 1;
    return failure ? -1 : 0;
}
