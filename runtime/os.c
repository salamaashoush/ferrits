// `node:os`: what the machine is, as node answers it.
//
// Every answer here is either a `uname` field, a file under `/proc`, or one
// syscall, and node reaches all three through libuv. Where libuv reads a file
// this reads the same file: `os.uptime()` from `/proc/uptime` and `os.cpus()`
// from `/proc/stat` and `/proc/cpuinfo`, because the numbers a different
// source answers are different numbers.
#include "collections.h"
#include "date.h"
#include "except.h"
#include "rt.h"
#include "text.h"

#include <errno.h>
#include <stdbool.h>
#ifndef __wasi__
#include <arpa/inet.h>
#include <ifaddrs.h>
#include <net/if.h>
#include <pwd.h>
#if defined(__linux__)
#include <netpacket/packet.h>
#elif defined(__APPLE__)
#include <net/if_dl.h>
#endif
#endif
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/resource.h>
#include <sys/utsname.h>
#include <time.h>
#include <unistd.h>

#if defined(__GLIBC__)
#include <gnu/libc-version.h>
#endif

#ifdef __wasi__
// WASI has no scheduler and no load to report: a process is at the
// priority it was given, which is the zero node calls normal, and asking
// for another is refused as a platform without one refuses it.
#define PRIO_PROCESS 0
static int getloadavg(double *a, int n) {
  (void)a;
  (void)n;
  return -1;
}
static int getpriority(int which, id_t who) {
  (void)which;
  (void)who;
  return 0;
}
static int setpriority(int which, id_t who, int prio) {
  (void)which;
  (void)who;
  (void)prio;
  errno = ENOSYS;
  return -1;
}
#endif

#if defined(__APPLE__)
#include <mach/mach.h>
#include <mach/mach_host.h>
#include <sys/sysctl.h>
#elif defined(__wasi__)
#else
#include <sys/syscall.h>
#include <sys/sysinfo.h>
#endif

// -------------------------------------------------------------- the strings

// node's `process.arch`, which is V8's name for the machine and not `uname`'s.
// `os.machine()` is the other one and answers `x86_64` where this answers
// `x64`; a program that compares against either wants the one it asked for.
// An answer that cannot change while the process runs, made once.
//
// Every one of these used to allocate a string per call: `os.arch()` in a loop
// was three bytes copied out of the bump allocator each time, and a program
// that reads `process.platform` per request paid for it per request. A
// persistent string is handed out as many times as asked and never counted,
// which is what a constant should cost.
static TsString *once(TsString **slot, const char *text) {
  if (!*slot) {
    *slot = ts_str_new_lit(text);
    (*slot)->rc = TS_RC_PERSISTENT;
  }
  return *slot;
}

TsString *ts_os_arch(void) {
  static TsString *slot = NULL;
#if defined(__x86_64__) || defined(_M_X64)
  return once(&slot, "x64");
#elif defined(__aarch64__)
  return once(&slot, "arm64");
#elif defined(__arm__)
  return once(&slot, "arm");
#elif defined(__i386__)
  return once(&slot, "ia32");
#elif defined(__powerpc64__)
  return once(&slot, "ppc64");
#elif defined(__s390x__)
  return once(&slot, "s390x");
#elif defined(__riscv) && __riscv_xlen == 64
  return once(&slot, "riscv64");
#elif defined(__loongarch64)
  return once(&slot, "loong64");
#elif defined(__wasm32__)
  // What node answers under a WebAssembly host is its own machine's; a
  // program compiled to WebAssembly has no other name for where it runs.
  return once(&slot, "wasm32");
#else
#error "unknown architecture: node's name for it has to be written down here"
#endif
}

TsString *ts_os_endianness(void) {
  static TsString *slot = NULL;
  const uint16_t one = 1;
  return once(&slot, *(const unsigned char *)&one ? "LE" : "BE");
}

// The three `uname` fields node exposes separately. One call each rather than
// one cached struct: none of them is hot, and a cache would be a static that
// the sanitiser build has to reason about for no gain.
// The four `uname` fields node exposes separately, each made once: a kernel's
// name and version do not change under a running process.
static TsString *uname_field(TsString **slot, int which) {
  if (*slot) return *slot;
  struct utsname u;
  if (uname(&u)) return once(slot, "");
  switch (which) {
    case 0: return once(slot, u.sysname);
    case 1: return once(slot, u.release);
    case 2: return once(slot, u.version);
    default: return once(slot, u.machine);
  }
}

#define UNAME(fn, which)                    \
  TsString *fn(void) {                      \
    static TsString *slot = NULL;           \
    return uname_field(&slot, (which));     \
  }

UNAME(ts_os_type, 0)
UNAME(ts_os_release, 1)
UNAME(ts_os_version, 2)
UNAME(ts_os_machine, 3)

TsString *ts_os_hostname(void) {
  static TsString *slot = NULL;
  if (slot) return slot;
  char buf[256];
  if (gethostname(buf, sizeof buf)) return once(&slot, "");
  buf[sizeof buf - 1] = 0;
  return once(&slot, buf);
}

// node's `uv_os_homedir`: `$HOME` first, and the password database only when
// the environment has nothing. Reading the database first would answer a
// different directory for a program run under `HOME=/somewhere-else`, which
// is how a test fixture isolates itself.
TsString *ts_os_homedir(void) {
  const char *h = getenv("HOME");
  if (h && *h) return ts_str_new_lit(h);
#ifndef __wasi__
  struct passwd pw, *out = NULL;
  char buf[4096];
  if (getpwuid_r(getuid(), &pw, buf, sizeof buf, &out) == 0 && out && out->pw_dir)
    return ts_str_new_lit(out->pw_dir);
#endif
  return ts_str_new_lit("");
}

// node's `os.tmpdir()`, including the trailing-slash rule: `TMPDIR=/tmp/`
// answers `/tmp`, and a single `/` stays as it is.
TsString *ts_os_tmpdir(void) {
  const char *p = getenv("TMPDIR");
  if (!p || !*p) p = getenv("TMP");
  if (!p || !*p) p = getenv("TEMP");
  if (!p || !*p) p = "/tmp";
  size_t n = strlen(p);
  if (n > 1 && p[n - 1] == '/' && !(n >= 3 && !strcmp(p + n - 3, "://"))) n--;
  char *b = bump(n + 1);
  memcpy(b, p, n);
  b[n] = 0;
  return tsi_str_alloc(b, (int64_t)n);
}

// ---------------------------------------------------------------- the sizes

// The first number on a line of `/proc/meminfo`, in bytes.
//
// libuv reads this file rather than `sysinfo`, and the two do not agree:
// `MemAvailable` counts reclaimable page cache and `sysinfo`'s `freeram` does
// not, so `os.freemem()` from the second is several gigabytes smaller than
// node's on the same machine.
#if !defined(__APPLE__)
static uint64_t meminfo(const char *key) {
  FILE *f = fopen("/proc/meminfo", "r");
  if (!f) return 0;
  char line[256];
  size_t klen = strlen(key);
  uint64_t out = 0;
  while (fgets(line, sizeof line, f)) {
    if (strncmp(line, key, klen)) continue;
    out = strtoull(line + klen, NULL, 10) * 1024;
    break;
  }
  fclose(f);
  return out;
}
#endif

double ts_os_totalmem(void) {
#if defined(__APPLE__)
  uint64_t v = 0;
  size_t n = sizeof v;
  int mib[2] = {CTL_HW, HW_MEMSIZE};
  if (sysctl(mib, 2, &v, &n, NULL, 0)) return 0;
  return (double)v;
#else
  uint64_t v = meminfo("MemTotal:");
  if (v) return (double)v;
#if defined(__wasi__)
  return 0;
#else
  struct sysinfo si;
  if (sysinfo(&si)) return 0;
  return (double)si.totalram * (double)si.mem_unit;
#endif
#endif
}

double ts_os_freemem(void) {
#if defined(__APPLE__)
  vm_statistics_data_t info;
  mach_msg_type_number_t count = sizeof info / sizeof(natural_t);
  if (host_statistics(mach_host_self(), HOST_VM_INFO, (host_info_t)&info, &count) !=
      KERN_SUCCESS)
    return 0;
  return (double)info.free_count * (double)sysconf(_SC_PAGESIZE);
#else
  uint64_t v = meminfo("MemAvailable:");
  if (v) return (double)v;
#if defined(__wasi__)
  return 0;
#else
  struct sysinfo si;
  if (sysinfo(&si)) return 0;
  return (double)si.freeram * (double)si.mem_unit;
#endif
#endif
}

// Seconds since boot, fractional, which is what `/proc/uptime` carries and
// what node prints. `sysinfo`'s `uptime` is whole seconds and would round
// every reading.
double ts_os_uptime(void) {
#if defined(__APPLE__)
  struct timeval boot;
  size_t n = sizeof boot;
  int mib[2] = {CTL_KERN, KERN_BOOTTIME};
  if (sysctl(mib, 2, &boot, &n, NULL, 0)) return 0;
  struct timespec now;
  clock_gettime(CLOCK_REALTIME, &now);
  return (double)(now.tv_sec - boot.tv_sec);
#else
  FILE *f = fopen("/proc/uptime", "r");
  if (!f) return 0;
  double up = 0;
  if (fscanf(f, "%lf", &up) != 1) up = 0;
  fclose(f);
  return up;
#endif
}

// What libuv's `uv_available_parallelism` answers: the affinity mask where the
// process has one, so a container pinned to four cores says four rather than
// the machine's count. `os.cpus().length` is the other question and stays the
// machine's.
double ts_os_parallelism(void) {
#if defined(__linux__)
  // The affinity mask through the raw syscall, because `sched_getaffinity` is
  // behind `_GNU_SOURCE` and the runtime is compiled without it. What this
  // buys is the answer libuv gives inside a container pinned to four cores,
  // which `_SC_NPROCESSORS_ONLN` does not know about.
  unsigned long mask[128];
  long got = syscall(SYS_sched_getaffinity, 0, sizeof mask, mask);
  if (got > 0) {
    int n = 0;
    for (size_t i = 0; i < (size_t)got / sizeof mask[0]; i++)
      for (unsigned long b = mask[i]; b; b &= b - 1) n++;
    if (n > 0) return (double)n;
  }
#endif
  long n = sysconf(_SC_NPROCESSORS_ONLN);
  return n > 0 ? (double)n : 1.0;
}

TsArray *ts_os_loadavg(void) {
  double a[3] = {0, 0, 0};
  if (getloadavg(a, 3) != 3) { a[0] = a[1] = a[2] = 0; }
  TsArray *out = ts_array_new(8, 3, NULL);
  memcpy(out->data, a, sizeof a);
  return out;
}

// ------------------------------------------------------------ the priorities

// node's scale rather than the kernel's, which happen to be the same on POSIX:
// libuv maps its six named constants straight onto `nice` values there.
double ts_os_get_priority(double pid) {
  errno = 0;
  int p = getpriority(PRIO_PROCESS, (id_t)pid);
  if (p == -1 && errno) tsi_throw_named("Error", strerror(errno));
  return (double)p;
}

// `setPriority([pid,] priority)`. The one-argument form is the priority, so
// what was written has to reach here: with a default of zero for the missing
// argument the two forms are indistinguishable, and `setPriority(10)` would
// have renumbered process 10.
void ts_os_set_priority(double a, double b, int64_t given) {
  id_t pid = given < 2 ? 0 : (id_t)a;
  int prio = (int)(given < 2 ? a : b);
  if (setpriority(PRIO_PROCESS, pid, prio))
    tsi_throw_named("Error", strerror(errno));
}

// ------------------------------------------------------------------- records

// The fields in layout order, which is alphabetical and is not the order node
// enumerates them in. `abi-check` holds both halves to `crates/ferrits/src/api/record.rs`.
typedef struct {
  double idle;
  double irq;
  double nice;
  double sys;
  double user;
} TsRecCpuTimes;

typedef struct {
  TsString *model;
  double speed;
  TsRecCpuTimes *times;
} TsRecCpuInfo;

typedef struct {
  double gid;
  TsString *homedir;
  TsString *shell;
  double uid;
  TsString *username;
} TsRecUserInfo;

#if !defined(__APPLE__)
// The model name every core reports, read once. `/proc/cpuinfo` repeats it per
// core and libuv takes the first; on ARM the key is `Hardware` or `Processor`
// instead, and where none of the three is there node answers `unknown`.
static void cpu_model(char *out, size_t cap) {
  snprintf(out, cap, "%s", "unknown");
  FILE *f = fopen("/proc/cpuinfo", "r");
  if (!f) return;
  static const char *keys[] = {"model name", "Hardware", "Processor"};
  char line[512];
  while (fgets(line, sizeof line, f)) {
    for (size_t k = 0; k < sizeof keys / sizeof *keys; k++) {
      size_t n = strlen(keys[k]);
      if (strncmp(line, keys[k], n)) continue;
      const char *c = strchr(line + n, ':');
      if (!c) continue;
      c++;
      while (*c == ' ' || *c == '\t') c++;
      size_t len = strlen(c);
      while (len && (c[len - 1] == '\n' || c[len - 1] == '\r')) len--;
      if (!len) continue;
      snprintf(out, cap, "%.*s", (int)len, c);
      fclose(f);
      return;
    }
  }
  fclose(f);
}

// Megahertz, from the frequency governor where the kernel exposes one and from
// `/proc/cpuinfo` otherwise. libuv reads the same two in the same order, and
// the first is in kilohertz.
static double cpu_speed(int i) {
  char path[128];
  snprintf(path, sizeof path,
           "/sys/devices/system/cpu/cpu%d/cpufreq/scaling_cur_freq", i);
  FILE *f = fopen(path, "r");
  if (f) {
    unsigned long long khz = 0;
    int got = fscanf(f, "%llu", &khz);
    fclose(f);
    if (got == 1 && khz) return (double)(khz / 1000);
  }
  f = fopen("/proc/cpuinfo", "r");
  if (!f) return 0;
  char line[512];
  int seen = -1;
  double mhz = 0;
  while (fgets(line, sizeof line, f)) {
    if (strncmp(line, "cpu MHz", 7)) continue;
    if (++seen != i) continue;
    const char *c = strchr(line, ':');
    if (c) mhz = strtod(c + 1, NULL);
    break;
  }
  fclose(f);
  return mhz;
}
#endif

TsArray *ts_os_cpus(const TsElemOps *ops, const TsElemOps *times_ops) {
  (void)times_ops;
  TsArray *out = ts_array_new(TS_PTR, 0, ops);
#if defined(__APPLE__)
  // libuv's `uv_cpu_info`, which is node's: the brand string, the per-core
  // ticks Mach keeps, and 2400 MHz where the kernel has no frequency to give,
  // which is every Apple Silicon machine.
  long ticks = sysconf(_SC_CLK_TCK);
  double mul = ticks > 0 ? (double)(1000 / ticks) : 10.0;
  char model[512];
  size_t size = sizeof model;
  if (sysctlbyname("machdep.cpu.brand_string", model, &size, NULL, 0) != 0) {
    size = sizeof model;
    if (sysctlbyname("hw.model", model, &size, NULL, 0) != 0) return out;
  }
  uint64_t hz = 0;
  size = sizeof hz;
  sysctlbyname("hw.cpufrequency", &hz, &size, NULL, 0);
  if (hz == 0) hz = 2400000000U;
  natural_t count = 0;
  mach_msg_type_number_t words = 0;
  processor_cpu_load_info_data_t *load = NULL;
  if (host_processor_info(mach_host_self(), PROCESSOR_CPU_LOAD_INFO, &count,
                          (processor_info_array_t *)&load, &words) != KERN_SUCCESS)
    return out;
  for (natural_t i = 0; i < count; i++) {
    TsRecCpuTimes *t = ts_alloc((int64_t)sizeof *t);
    t->user = (double)load[i].cpu_ticks[CPU_STATE_USER] * mul;
    t->nice = (double)load[i].cpu_ticks[CPU_STATE_NICE] * mul;
    t->sys = (double)load[i].cpu_ticks[CPU_STATE_SYSTEM] * mul;
    t->idle = (double)load[i].cpu_ticks[CPU_STATE_IDLE] * mul;
    t->irq = 0;
    TsRecCpuInfo *c = ts_alloc((int64_t)sizeof *c);
    c->model = ts_str_new_lit(model);
    c->speed = (double)(hz / 1000000);
    c->times = t;
    ts_store_ptr(ts_array_push_slot(out), c);
  }
  vm_deallocate(mach_task_self(), (vm_address_t)load, words * sizeof(integer_t));
  return out;
#else
  // Ticks to milliseconds, which is what node reports. `_SC_CLK_TCK` is 100
  // everywhere this runs, so the multiplier is 10 and not a rounding question.
  long ticks = sysconf(_SC_CLK_TCK);
  double mul = ticks > 0 ? 1000.0 / (double)ticks : 10.0;
  char model[256];
  cpu_model(model, sizeof model);
  FILE *f = fopen("/proc/stat", "r");
  if (!f) return out;
  char line[512];
  int i = 0;
  while (fgets(line, sizeof line, f)) {
    // `%u` skips leading space, so the aggregate `cpu  ...` line matches the
    // per-core pattern and reads its first number as a core index. libuv skips
    // the first line for the same reason; this asks for the digit instead, so
    // it does not depend on that line being first.
    if (strncmp(line, "cpu", 3) || line[3] < '0' || line[3] > '9') continue;
    unsigned cpu = 0;
    unsigned long long user = 0, nice = 0, sys = 0, idle = 0, iowait = 0, irq = 0;
    if (sscanf(line, "cpu%u %llu %llu %llu %llu %llu %llu", &cpu, &user, &nice,
               &sys, &idle, &iowait, &irq) != 7)
      continue;
    TsRecCpuTimes *t = ts_alloc((int64_t)sizeof *t);
    t->user = (double)user * mul;
    t->nice = (double)nice * mul;
    t->sys = (double)sys * mul;
    t->idle = (double)idle * mul;
    t->irq = (double)irq * mul;
    TsRecCpuInfo *c = ts_alloc((int64_t)sizeof *c);
    c->model = ts_str_new_lit(model);
    c->speed = cpu_speed(i);
    c->times = t;
    ts_store_ptr(ts_array_push_slot(out), c);
    i++;
  }
  fclose(f);
  return out;
#endif
}

// node's `uv_os_get_passwd`, whose `homedir` is the password database's and
// not `$HOME`: `os.homedir()` and `os.userInfo().homedir` are two questions
// and node answers them from two places.
TsRecUserInfo *ts_os_user_info(const TsElemOps *ops) {
  (void)ops;
#ifdef __wasi__
  // WASI has no users: no `getuid`, no password database. node under a
  // WASI host has no `os` at all, so there is no answer to match.
  tsi_throw_named("SystemError", "user info is unavailable");
#else
  struct passwd pw, *got = NULL;
  char buf[4096];
  if (getpwuid_r(getuid(), &pw, buf, sizeof buf, &got) != 0 || !got)
    tsi_throw_named("SystemError", "user info is unavailable");
  TsRecUserInfo *r = ts_alloc((int64_t)sizeof *r);
  r->uid = (double)got->pw_uid;
  r->gid = (double)got->pw_gid;
  r->username = ts_str_new_lit(got->pw_name ? got->pw_name : "");
  r->homedir = ts_str_new_lit(got->pw_dir ? got->pw_dir : "");
  // `null` where the platform has no shell, which is the singleton and not a
  // null pointer: a null pointer is `undefined`, and this field, being a
  // `string | null`, reads one as a string.
  r->shell = got->pw_shell ? ts_str_new_lit(got->pw_shell) : tsi_null;
  return r;
#endif
}

// ---------------------------------------------------------------- the report

// `process.report.getReport().header`, in layout order. The word after the
// fields says which keys are there, one bit a field in that order: node
// leaves `cwd` and the two glibc keys out rather than answering `undefined`.
typedef struct {
  TsString *arch;
  TsString *cwd;
  TsString *dumpEventTime;
  TsString *dumpEventTimeStamp;
  TsString *event;
  TsString *filename;
  TsString *glibcVersionCompiler;
  TsString *glibcVersionRuntime;
  TsString *host;
  TsString *osMachine;
  TsString *osName;
  TsString *osRelease;
  TsString *osVersion;
  TsString *platform;
  double processId;
  TsString *trigger;
  double wordSize;
  int32_t present;
} TsRecReportHeader;

#define TSI_REPORT_FIELDS 17
#define TSI_REPORT_HAS_CWD (1 << 1)
#define TSI_REPORT_HAS_GLIBC_COMPILER (1 << 6)
#define TSI_REPORT_HAS_GLIBC_RUNTIME (1 << 7)

typedef struct {
  TsRecReportHeader *header;
} TsRecReport;

// `sys.c`'s, so the two cannot answer differently from `process.platform` and
// `process.pid`.
TsString *ts_platform(void);
double ts_pid(void);

TsRecReport *ts_process_report(const TsElemOps *ops, const TsElemOps *header_ops) {
  (void)ops;
  (void)header_ops;
  TsRecReportHeader *h = ts_alloc((int64_t)sizeof *h);
  h->present = (1 << TSI_REPORT_FIELDS) - 1;
  h->event = ts_str_new_lit("JavaScript API");
  h->trigger = ts_str_new_lit("GetReport");
  // The file a written report went to, and this one was not written. The
  // singleton, a null pointer being `undefined`.
  h->filename = tsi_null;
  // One reading for both, so the two cannot straddle a second. The first is
  // local time under a `Z`, which is what node writes: it formats
  // `localtime_r` and appends the letter whatever the zone is. The zone is
  // `Date`'s, WASI's `localtime_r` having none.
  struct timespec now;
  clock_gettime(CLOCK_REALTIME, &now);
  time_t wall = now.tv_sec + (time_t)tsi_date_zone_offset((int64_t)now.tv_sec);
  struct tm local;
  gmtime_r(&wall, &local);
  char text[64];
  snprintf(text, sizeof text, "%4d-%02d-%02dT%02d:%02d:%02dZ", local.tm_year + 1900,
           local.tm_mon + 1, local.tm_mday, local.tm_hour, local.tm_min, local.tm_sec);
  h->dumpEventTime = ts_str_new_lit(text);
  snprintf(text, sizeof text, "%lld",
           (long long)now.tv_sec * 1000 + (long long)(now.tv_nsec / 1000000));
  h->dumpEventTimeStamp = ts_str_new_lit(text);
  h->processId = ts_pid();
  char dir[4096];
  if (getcwd(dir, sizeof dir)) {
    h->cwd = ts_str_new_lit(dir);
  } else {
    h->cwd = NULL;
    h->present &= ~TSI_REPORT_HAS_CWD;
  }
#if defined(__GLIBC__)
  h->glibcVersionRuntime = ts_str_new_lit(gnu_get_libc_version());
  snprintf(text, sizeof text, "%d.%d", __GLIBC__, __GLIBC_MINOR__);
  h->glibcVersionCompiler = ts_str_new_lit(text);
#else
  h->glibcVersionRuntime = NULL;
  h->glibcVersionCompiler = NULL;
  h->present &= ~(TSI_REPORT_HAS_GLIBC_RUNTIME | TSI_REPORT_HAS_GLIBC_COMPILER);
#endif
  h->wordSize = (double)(sizeof(void *) * 8);
  h->arch = ts_os_arch();
  h->platform = ts_platform();
  h->osName = ts_os_type();
  h->osRelease = ts_os_release();
  h->osVersion = ts_os_version();
  h->osMachine = ts_os_machine();
  h->host = ts_os_hostname();
  TsRecReport *r = ts_alloc((int64_t)sizeof *r);
  r->header = h;
  return r;
}

typedef struct {
  TsString *address;
  TsString *cidr;
  TsString *family;
  bool internal;
  TsString *mac;
  TsString *name;
  TsString *netmask;
  double scopeid;
} TsRecNetIfaceRaw;

#ifndef __wasi__
static int mask_prefix_bits(const uint8_t *bytes, size_t n) {
  int bits = 0;
  for (size_t i = 0; i < n; i++) {
    uint8_t b = bytes[i];
    if (b == 0xff) {
      bits += 8;
    } else {
      while (b & 0x80) {
        bits++;
        b <<= 1;
      }
      break;
    }
  }
  return bits;
}

static void find_mac_for_iface(struct ifaddrs *head, const char *name,
                               char out[18]) {
  strcpy(out, "00:00:00:00:00:00");
  for (struct ifaddrs *p = head; p; p = p->ifa_next) {
    if (!p->ifa_name || !p->ifa_addr || strcmp(p->ifa_name, name) != 0) continue;
#if defined(__linux__)
    if (p->ifa_addr->sa_family == AF_PACKET) {
      const struct sockaddr_ll *sll = (const struct sockaddr_ll *)(const void *)p->ifa_addr;
      if (sll->sll_halen == 6) {
        snprintf(out, 18, "%02x:%02x:%02x:%02x:%02x:%02x",
                 sll->sll_addr[0], sll->sll_addr[1], sll->sll_addr[2],
                 sll->sll_addr[3], sll->sll_addr[4], sll->sll_addr[5]);
        return;
      }
    }
#elif defined(__APPLE__)
    if (p->ifa_addr->sa_family == AF_LINK) {
      const struct sockaddr_dl *sdl = (const struct sockaddr_dl *)(const void *)p->ifa_addr;
      if (sdl->sdl_alen == 6) {
        const uint8_t *ll = (const uint8_t *)(sdl->sdl_data + sdl->sdl_nlen);
        snprintf(out, 18, "%02x:%02x:%02x:%02x:%02x:%02x",
                 ll[0], ll[1], ll[2], ll[3], ll[4], ll[5]);
        return;
      }
    }
#endif
  }
}
#endif

TsArray *ts_os_network_interfaces(const TsElemOps *ops) {
  TsArray *out = ts_array_new(TS_PTR, 0, ops);
#ifndef __wasi__
  struct ifaddrs *ifap = NULL;
  if (getifaddrs(&ifap) != 0) return out;
  for (struct ifaddrs *ifa = ifap; ifa; ifa = ifa->ifa_next) {
    if (!ifa->ifa_name || !ifa->ifa_addr) continue;
    if (!(ifa->ifa_flags & IFF_UP)) continue;
    int fam = ifa->ifa_addr->sa_family;
    if (fam != AF_INET && fam != AF_INET6) continue;
    char addr[INET6_ADDRSTRLEN];
    char mask[INET6_ADDRSTRLEN];
    char cidr[INET6_ADDRSTRLEN + 8];
    char mac[18];
    addr[0] = '\0';
    mask[0] = '\0';
    int has_cidr = 0;
    double scopeid = 0.0;
    if (fam == AF_INET) {
      const struct sockaddr_in *sin = (const struct sockaddr_in *)(const void *)ifa->ifa_addr;
      if (!inet_ntop(AF_INET, &sin->sin_addr, addr, sizeof addr)) continue;
      if (ifa->ifa_netmask && ifa->ifa_netmask->sa_family == AF_INET) {
        const struct sockaddr_in *ms = (const struct sockaddr_in *)(const void *)ifa->ifa_netmask;
        if (inet_ntop(AF_INET, &ms->sin_addr, mask, sizeof mask)) {
          int bits = mask_prefix_bits((const uint8_t *)&ms->sin_addr, 4);
          snprintf(cidr, sizeof cidr, "%s/%d", addr, bits);
          has_cidr = 1;
        }
      }
    } else {
      const struct sockaddr_in6 *sin6 = (const struct sockaddr_in6 *)(const void *)ifa->ifa_addr;
      if (!inet_ntop(AF_INET6, &sin6->sin6_addr, addr, sizeof addr)) continue;
      scopeid = (double)sin6->sin6_scope_id;
      if (ifa->ifa_netmask && ifa->ifa_netmask->sa_family == AF_INET6) {
        const struct sockaddr_in6 *ms6 = (const struct sockaddr_in6 *)(const void *)ifa->ifa_netmask;
        if (inet_ntop(AF_INET6, &ms6->sin6_addr, mask, sizeof mask)) {
          int bits = mask_prefix_bits((const uint8_t *)&ms6->sin6_addr, 16);
          snprintf(cidr, sizeof cidr, "%s/%d", addr, bits);
          has_cidr = 1;
        }
      }
    }
    find_mac_for_iface(ifap, ifa->ifa_name, mac);
    TsRecNetIfaceRaw *r = ts_alloc((int64_t)sizeof *r);
    r->address = ts_str_new_lit(addr);
    r->cidr = has_cidr ? ts_str_new_lit(cidr) : (TsString *)tsi_null;
    r->family = ts_str_new_lit(fam == AF_INET6 ? "IPv6" : "IPv4");
    r->internal = (ifa->ifa_flags & IFF_LOOPBACK) != 0;
    r->mac = ts_str_new_lit(mac);
    r->name = ts_str_new_lit(ifa->ifa_name);
    r->netmask = ts_str_new_lit(mask);
    r->scopeid = scopeid;
    ts_store_ptr(ts_array_push_slot(out), r);
  }
  freeifaddrs(ifap);
#endif
  return out;
}

// -------------------------------------------------------- `process.report`

static int32_t report_compact = 0;
static int32_t report_on_fatal = 0;
static int32_t report_on_signal = 0;
static int32_t report_on_uncaught = 0;
static int32_t report_exclude_network = 0;
static int32_t report_exclude_env = 0;
static char report_directory[1024] = "";
static char report_filename[1024] = "";
static char report_signal[64] = "SIGUSR2";
static int report_seq = 0;

int32_t ts_report_compact(void) { return report_compact; }
void ts_report_set_compact(int32_t v) { report_compact = v ? 1 : 0; }
int32_t ts_report_on_fatal(void) { return report_on_fatal; }
void ts_report_set_on_fatal(int32_t v) { report_on_fatal = v ? 1 : 0; }
int32_t ts_report_on_signal(void) { return report_on_signal; }
void ts_report_set_on_signal(int32_t v) { report_on_signal = v ? 1 : 0; }
int32_t ts_report_on_uncaught(void) { return report_on_uncaught; }
void ts_report_set_on_uncaught(int32_t v) { report_on_uncaught = v ? 1 : 0; }
int32_t ts_report_exclude_network(void) { return report_exclude_network; }
void ts_report_set_exclude_network(int32_t v) { report_exclude_network = v ? 1 : 0; }
int32_t ts_report_exclude_env(void) { return report_exclude_env; }
void ts_report_set_exclude_env(int32_t v) { report_exclude_env = v ? 1 : 0; }

TsString *ts_report_directory(void) { return ts_str_new_lit(report_directory); }
void ts_report_set_directory(TsString *s) {
  const char *c = s ? tsi_cstr(s) : "";
  snprintf(report_directory, sizeof report_directory, "%s", c);
}
TsString *ts_report_filename(void) { return ts_str_new_lit(report_filename); }
void ts_report_set_filename(TsString *s) {
  const char *c = s ? tsi_cstr(s) : "";
  snprintf(report_filename, sizeof report_filename, "%s", c);
}
TsString *ts_report_signal(void) { return ts_str_new_lit(report_signal); }
void ts_report_set_signal(TsString *s) {
  const char *c = s ? tsi_cstr(s) : "SIGUSR2";
  snprintf(report_signal, sizeof report_signal, "%s", c);
}

TsString *ts_process_write_report(TsString *filename, void *err) {
  (void)err;
  char path[2048];
  const char *given = (filename && filename->len > 0) ? tsi_cstr(filename) : NULL;
  if (!given && report_filename[0] != '\0') given = report_filename;
  if (given) {
    if (report_directory[0] != '\0' && given[0] != '/') {
      snprintf(path, sizeof path, "%s/%s", report_directory, given);
    } else {
      snprintf(path, sizeof path, "%s", given);
    }
  } else {
    struct timespec now;
    clock_gettime(CLOCK_REALTIME, &now);
    struct tm t;
    gmtime_r(&now.tv_sec, &t);
    int seq = ++report_seq;
    char auto_name[128];
    snprintf(auto_name, sizeof auto_name,
             "report.%04d%02d%02d.%02d%02d%02d.%d.0.%03d.json",
             t.tm_year + 1900, t.tm_mon + 1, t.tm_mday,
             t.tm_hour, t.tm_min, t.tm_sec, (int)ts_pid(), seq);
    if (report_directory[0] != '\0') {
      snprintf(path, sizeof path, "%s/%s", report_directory, auto_name);
    } else {
      snprintf(path, sizeof path, "%s", auto_name);
    }
  }
  FILE *fp = fopen(path, "w");
  if (!fp) {
    char msg[256];
    snprintf(msg, sizeof msg, "Failed to write diagnostic report to %s", path);
    tsi_throw_named("Error", msg);
  }
  const char *nl = report_compact ? "" : "\n";
  const char *sp = report_compact ? "" : "  ";
  fprintf(fp, "{%s%s\"header\": {%s%s%s\"event\": \"JavaScript API\",%s%s%s\"trigger\": \"GetReport\",%s%s%s\"filename\": \"%s\",%s%s%s\"processId\": %d,%s%s%s\"platform\": \"%s\",%s%s%s\"arch\": \"%s\"%s%s}%s}%s",
          nl, sp, nl, sp, sp, nl, sp, sp, nl, sp, sp, path, nl, sp, sp, (int)ts_pid(),
          nl, sp, sp, tsi_cstr(ts_platform()), nl, sp, sp, tsi_cstr(ts_os_arch()), nl, sp, nl, nl);
  fclose(fp);
  fprintf(stderr, "\nWriting Node.js report to file: %s\nNode.js report completed\n", path);
  fflush(stderr);
  return ts_str_new_lit(path);
}
