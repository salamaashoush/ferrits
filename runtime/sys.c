// The clock, console.log, and the node surface: process, fs and path.
#include "async.h"
#include "pool.h"
#include "rt.h"
#include "collections.h"
#include "except.h"
#include "text.h"

#include <dirent.h>
#include <errno.h>
#include <locale.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

// -------------------------------------------------------------------- time

int64_t ts_now_ms(void) {
  struct timespec ts;
  clock_gettime(CLOCK_MONOTONIC, &ts);
  return (int64_t)ts.tv_sec * 1000 + ts.tv_nsec / 1000000;
}

// ------------------------------------------------------------- console.log

static int log_first = 1;
static FILE *log_out = NULL;

void ts_log_begin(void) {
  log_first = 1;
  log_out = stdout;
}
void ts_err_begin(void) {
  log_first = 1;
  log_out = stderr;
}
void ts_log_end(void) { fputc('\n', log_out ? log_out : stdout); }
void ts_err_end(void) { ts_log_end(); }

static void sep(void) {
  if (!log_out) log_out = stdout;
  if (!log_first) fputc(' ', log_out);
  log_first = 0;
}

void ts_log_str(TsString *s) {
  sep();
  fwrite(ts_str_flatten(s), 1, (size_t)s->len, log_out);
}

void ts_log_num(double x) {
  sep();
  // `console.log(-0)` shows the sign; `String(-0)` does not. Both are JS.
  if (x == 0 && signbit(x)) {
    fputs("-0", log_out);
    return;
  }
  TsString *s = ts_num_to_str(x);
  fwrite(ts_str_flatten(s), 1, (size_t)s->len, log_out);
}

void ts_log_int(int64_t v) {
  char buf[24];
  int n = snprintf(buf, sizeof buf, "%lld", (long long)v);
  sep();
  fwrite(buf, 1, (size_t)n, log_out);
}

void ts_log_bool(int32_t b) {
  sep();
  fputs(b ? "true" : "false", log_out);
}

// ------------------------------------------------------------ node surface

static TsArray *argv_cache = NULL;
static TsMap *env_cache = NULL;
extern char **environ;

void ts_init_argv(int argc, char **argv) {
  setlocale(LC_ALL, "");
  argv_cache = ts_array_new(8, 0, &ts_elem_str);
  argv_cache->rc = TS_RC_PERSISTENT;
  // process.argv[0] is the executable and [1] is the script; a compiled
  // binary has no script, so the executable is repeated to keep the familiar
  // "user arguments start at index 2" shape.
  for (int i = 0; i < argc + 1; i++) {
    TsString *s = ts_str_new_lit(i == 0 ? argv[0] : argv[i - 1]);
    memcpy(ts_array_push_slot(argv_cache), &s, 8);
  }
}

TsArray *ts_argv(void) {
  if (!argv_cache) {
    argv_cache = ts_array_new(8, 0, &ts_elem_str);
    argv_cache->rc = TS_RC_PERSISTENT;
  }
  return argv_cache;
}

TsMap *ts_env(void) {
  if (env_cache) return env_cache;
  env_cache = ts_map_new(1, NULL);
  tsi_map_persist(env_cache);
  for (char **e = environ; e && *e; e++) {
    const char *eq = strchr(*e, '=');
    if (!eq) continue;
    int64_t kn = eq - *e;
    char *kb = bump((size_t)kn + 1);
    memcpy(kb, *e, (size_t)kn);
    kb[kn] = 0;
    TsString *k = tsi_str_alloc(kb, kn);
    TsString *v = ts_str_new_lit(eq + 1);
    uint64_t *slot = ts_map_insert(env_cache, 0, k);
    memcpy(slot, &v, 8);
  }
  return env_cache;
}

[[noreturn]] void ts_exit(double code) { exit((int)code); }

TsString *ts_cwd(void) {
  char buf[4096];
  if (!getcwd(buf, sizeof buf)) return ts_str_new_lit("");
  return ts_str_new_lit(buf);
}

// Errors surface as a thrown `Error`, so `try`/`catch` works on IO.
//
// The object has to be the one the program would have built, or catching it
// reads a field that is not there: extending `Error` puts a vtable pointer in
// front of the message and makes every offset here wrong. The compiler says
// what the layout is at startup, and this fills that in rather than inventing
// its own.
[[noreturn]] static void throw_errno(const char *what, TsString *path) {
  char buf[1024];
  snprintf(buf, sizeof buf, "%s '%.*s': %s", what, (int)path->len,
           ts_str_flatten(path), strerror(errno));
  TsString *msg = ts_str_new_lit(buf);
  if (!tsi_error_size) {
    // No `Error` of the shape this knows how to fill in, so there is nothing
    // the program could usefully catch. Report it and stop.
    fputs("Uncaught Error: ", stderr);
    fwrite(ts_str_flatten(msg), 1, (size_t)msg->len, stderr);
    fputc('\n', stderr);
    exit(1);
  }
  void *err = ts_alloc((int64_t)tsi_error_size);
  if (tsi_error_vtable) memcpy(err, &tsi_error_vtable, sizeof tsi_error_vtable);
  memcpy((char *)err + tsi_error_msg_off, &msg, sizeof msg);
  ts_throw(err, tsi_error_ops);
}

TsString *ts_read_file(TsString *path) {
  FILE *f = fopen(tsi_cstr(path), "rb");
  if (!f) throw_errno("ENOENT: cannot open", path);
  fseek(f, 0, SEEK_END);
  long n = ftell(f);
  fseek(f, 0, SEEK_SET);
  char *buf = bump((size_t)n + 1);
  size_t got = fread(buf, 1, (size_t)n, f);
  fclose(f);
  buf[got] = 0;
  return tsi_str_alloc(buf, (int64_t)got);
}

void ts_write_file(TsString *path, TsString *data, int32_t append) {
  FILE *f = fopen(tsi_cstr(path), append ? "ab" : "wb");
  if (!f) throw_errno("EACCES: cannot write", path);
  fwrite(ts_str_flatten(data), 1, (size_t)data->len, f);
  fclose(f);
}

int32_t ts_exists(TsString *path) { return access(tsi_cstr(path), F_OK) == 0; }

TsArray *ts_readdir(TsString *path) {
  DIR *d = opendir(tsi_cstr(path));
  if (!d) throw_errno("ENOENT: cannot read directory", path);
  TsArray *out = ts_array_new(8, 0, &ts_elem_str);
  struct dirent *e;
  while ((e = readdir(d))) {
    if (!strcmp(e->d_name, ".") || !strcmp(e->d_name, "..")) continue;
    TsString *s = ts_str_new_lit(e->d_name);
    memcpy(ts_array_push_slot(out), &s, 8);
  }
  closedir(d);
  return out;
}

void ts_mkdir(TsString *path, int32_t recursive) {
  const char *p = tsi_cstr(path);
  if (!recursive) {
    if (mkdir(p, 0777) && errno != EEXIST) throw_errno("EACCES: cannot mkdir", path);
    return;
  }
  char buf[4096];
  snprintf(buf, sizeof buf, "%s", p);
  for (char *c = buf + 1; *c; c++) {
    if (*c != '/') continue;
    *c = 0;
    mkdir(buf, 0777);
    *c = '/';
  }
  if (mkdir(buf, 0777) && errno != EEXIST) throw_errno("EACCES: cannot mkdir", path);
}

void ts_unlink(TsString *path) {
  if (remove(tsi_cstr(path))) throw_errno("ENOENT: cannot remove", path);
}

TsString *ts_path_join(TsArray *parts) {
  char buf[4096];
  size_t n = 0;
  for (int64_t i = 0; i < parts->len; i++) {
    TsString *p = ts_load_ptr(parts->data + i * 8);
    if (p->len == 0) continue;
    const char *d = ts_str_flatten(p);
    int64_t len = p->len;
    if (n && d[0] == '/') { d++; len--; }
    if (n && buf[n - 1] != '/') buf[n++] = '/';
    while (len && d[len - 1] == '/') len--;
    if (n + (size_t)len >= sizeof buf) trap("path too long");
    memcpy(buf + n, d, (size_t)len);
    n += (size_t)len;
  }
  buf[n] = 0;
  char *out = bump(n + 1);
  memcpy(out, buf, n + 1);
  return tsi_str_alloc(out, (int64_t)n);
}

TsString *ts_basename(TsString *p) {
  const char *d = tsi_cstr(p);
  const char *slash = strrchr(d, '/');
  return ts_str_new_lit(slash ? slash + 1 : d);
}

TsString *ts_dirname(TsString *p) {
  const char *d = tsi_cstr(p);
  const char *slash = strrchr(d, '/');
  if (!slash) return ts_str_new_lit(".");
  if (slash == d) return ts_str_new_lit("/");
  char *b = bump((size_t)(slash - d) + 1);
  memcpy(b, d, (size_t)(slash - d));
  b[slash - d] = 0;
  return tsi_str_alloc(b, slash - d);
}

TsString *ts_extname(TsString *p) {
  TsString *base = ts_basename(p);
  const char *d = tsi_cstr(base);
  const char *dot = strrchr(d, '.');
  if (!dot || dot == d) return ts_str_new_lit("");
  return ts_str_new_lit(dot);
}

TsString *ts_platform(void) {
#if defined(__APPLE__)
  return ts_str_new_lit("darwin");
#elif defined(_WIN32)
  return ts_str_new_lit("win32");
#else
  return ts_str_new_lit("linux");
#endif
}



// `fs/promises.readFile`, which is the first thing to use the threadpool.
//
// POSIX has no portable asynchronous file read, so this is a blocking one on
// another thread. Nothing `read_run` touches is counted: the bump allocator is
// a single unlocked global, so the bytes cross as plain memory and the string
// is built in `read_done`, back on the loop thread.
typedef struct {
  TsWork w;
  TsPromise *promise;
  char *path;
  char *data;
  int64_t len;
  int err;
} ReadWork;

static void read_run(TsWork *w) {
  ReadWork *r = (ReadWork *)w;
  FILE *f = fopen(r->path, "rb");
  if (!f) {
    r->err = errno ? errno : ENOENT;
    return;
  }
  if (fseek(f, 0, SEEK_END) != 0) {
    r->err = errno ? errno : EIO;
    fclose(f);
    return;
  }
  long n = ftell(f);
  if (n < 0) {
    r->err = errno ? errno : EIO;
    fclose(f);
    return;
  }
  rewind(f);
  char *buf = malloc((size_t)n + 1);
  if (!buf) {
    r->err = ENOMEM;
    fclose(f);
    return;
  }
  size_t got = fread(buf, 1, (size_t)n, f);
  buf[got] = 0;
  r->data = buf;
  r->len = (int64_t)got;
  fclose(f);
}

static void read_done(TsWork *w) {
  ReadWork *r = (ReadWork *)w;
  if (r->err) {
    char msg[1024];
    // node's wording, because a program that prints `e.message` prints this.
    snprintf(msg, sizeof msg, "ENOENT: no such file or directory, open \'%s\'",
             r->path);
    tsi_promise_settle_error(r->promise, msg);
  } else {
    // The bytes came from malloc on another thread, so they are copied into a
    // block this allocator owns before a string can point at them.
    char *owned = tsi_bump_k((size_t)r->len + 1, TS_K_STR_DATA);
    memcpy(owned, r->data, (size_t)r->len + 1);
    tsi_promise_settle_str(r->promise, tsi_str_alloc(owned, r->len));
  }
  ts_promise_drop(r->promise);
  free(r->path);
  free(r->data);
  free(r);
}

TsPromise *ts_read_file_async(TsString *path) {
  ReadWork *r = calloc(1, sizeof *r);
  if (!r) trap("out of memory starting a file read");
  r->w.run = read_run;
  r->w.done = read_done;
  r->promise = tsi_promise_for_str();
  const char *p = tsi_cstr(path);
  r->path = strdup(p ? p : "");
  // One reference for the work and one for whoever awaits it.
  ts_promise_dup(r->promise);
  if (!tsi_loop_submit(&r->w)) {
    tsi_promise_settle_error(r->promise, "could not start a file read");
    ts_promise_drop(r->promise);
    free(r->path);
    free(r);
  }
  return r->promise;
}
