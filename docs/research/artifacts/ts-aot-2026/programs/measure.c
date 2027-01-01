// Runs one command and writes one line to file descriptor 3:
//   wall_ms user_ms system_ms peak_memory_kib exit_code signal timed_out
// Usage: measure [-c 2-5,8] [-t seconds] command [arguments]
// It is small on purpose: Linux counts the memory of the parent before exec into the peak of the child.
#define _GNU_SOURCE
#include <fcntl.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/resource.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
#ifdef __linux__
#include <sched.h>
#endif

static volatile sig_atomic_t child, late;
static void on_alarm(int s) {
  (void)s;
  late = 1;
  if (child > 0) kill(-(pid_t)child, SIGKILL);
}
static double now(void) {
  struct timespec t;
  clock_gettime(CLOCK_MONOTONIC, &t);
  return (double)t.tv_sec * 1e3 + (double)t.tv_nsec / 1e6;
}

int main(int argc, char **argv) {
  const char *cpus = NULL;
  int limit = 0, at = 1;
  while (at + 1 < argc && argv[at][0] == '-') {
    if (!strcmp(argv[at], "-c")) cpus = argv[at + 1];
    else if (!strcmp(argv[at], "-t")) limit = atoi(argv[at + 1]);
    else return 2;
    at += 2;
  }
  if (at >= argc) return 2;
  fcntl(3, F_SETFD, FD_CLOEXEC);
#ifdef __linux__
  if (cpus && *cpus) {
    cpu_set_t set;
    CPU_ZERO(&set);
    const char *p = cpus;
    while (*p) {
      char *end;
      long from = strtol(p, &end, 10), to = from;
      if (end == p) return 2;
      if (*end == '-') to = strtol(end + 1, &end, 10);
      for (long c = from; c <= to; c++) CPU_SET((int)c, &set);
      p = *end == ',' ? end + 1 : end;
    }
    if (sched_setaffinity(0, sizeof set, &set)) {
      perror("sched_setaffinity");
      return 2;
    }
  }
#else
  (void)cpus;  // macOS cannot pin a process to a core.
#endif
  signal(SIGALRM, on_alarm);
  double start = now();
  pid_t pid = fork();
  if (pid < 0) return 2;
  if (pid == 0) {
    setpgid(0, 0);
    execvp(argv[at], argv + at);
    perror(argv[at]);
    _exit(127);
  }
  setpgid(pid, pid);
  child = pid;
  if (limit) alarm((unsigned)limit);
  int status;
  struct rusage u;
  while (wait4(pid, &status, 0, &u) < 0) {
  }
  double end = now();
#ifdef __APPLE__
  long kib = u.ru_maxrss / 1024;
#else
  long kib = u.ru_maxrss;
#endif
  dprintf(3, "%.3f %.3f %.3f %ld %d %d %d\n", end - start,
          (double)u.ru_utime.tv_sec * 1e3 + (double)u.ru_utime.tv_usec / 1e3,
          (double)u.ru_stime.tv_sec * 1e3 + (double)u.ru_stime.tv_usec / 1e3, kib,
          WIFEXITED(status) ? WEXITSTATUS(status) : -1, WIFSIGNALED(status) ? WTERMSIG(status) : 0, (int)late);
  return 0;
}
