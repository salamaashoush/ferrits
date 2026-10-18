// The WASI host: what the three ABIs share, for the units that adapt them.
//
// There is one host. It has descriptors in a sandbox that is the preopens
// table, streams over them, sockets, clocks, random bytes, the arguments and
// the environment, and one table of handles that every version of WASI hands
// a guest indices into. `wasi.c` is that host. `wasi1.c`, `wasi2.c` and
// `wasi3.c` are the three ABIs a module reaches it through: preview 1's
// flat calls with an errno, preview 2's canonical ABI with resources and
// pollables, and preview 3's asynchronous canonical ABI with streams,
// futures and waitable sets. An adapter decodes what the guest passed,
// calls the host, and encodes what the host answered in the layout its
// version fixes; nothing about a file or a socket is decided in one.
//
// Every guest pointer is an offset into the module's linear memory and is
// checked against it before a byte is touched. A module is somebody else's
// bytes deciding where this program writes, so `tsi_wasi_guest` and
// `tsi_wasi_area` are the two ways memory is reached: the first answers NULL
// past the end, which preview 1 carries back as an errno, and the second
// traps, which is what a component's pointer outside its memory is.
//
// Every integer written back is written little-endian by hand. wasm's memory
// is little-endian whatever the host is, and a `memcpy` of a host `int64_t`
// would be right on one machine and wrong on another.
#ifndef TS_WASI_HOST_H
#define TS_WASI_HOST_H

#include "addr.h"
#include "wasi.h"

#include <dirent.h>
#include <netdb.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <poll.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <time.h>

// ------------------------------------------------------------ guest memory

char *tsi_wasi_guest(TsWasmMemory *m, int64_t off, int64_t len);
char *tsi_wasi_area(TsWasmMemory *m, int32_t ptr, int64_t n);

static inline void tsi_wasi_put_u16(char *p, uint16_t v) {
  p[0] = (char)(v & 0xff);
  p[1] = (char)((v >> 8) & 0xff);
}

static inline void tsi_wasi_put_u32(char *p, uint32_t v) {
  for (int i = 0; i < 4; i++) p[i] = (char)((v >> (i * 8)) & 0xff);
}

static inline void tsi_wasi_put_u64(char *p, uint64_t v) {
  for (int i = 0; i < 8; i++) p[i] = (char)((v >> (i * 8)) & 0xff);
}

static inline uint32_t tsi_wasi_get_u32(const char *p) {
  uint32_t v = 0;
  for (int i = 0; i < 4; i++) v |= (uint32_t)(unsigned char)p[i] << (i * 8);
  return v;
}

static inline uint64_t tsi_wasi_get_u64(const char *p) {
  uint64_t v = 0;
  for (int i = 0; i < 8; i++) v |= (uint64_t)(unsigned char)p[i] << (i * 8);
  return v;
}

// The two context slots the async ABI gives a guest thread, which is
// where a 0.3 module keeps its stack pointer. A call into the guest from
// the host starts on a fresh thread, so the slots are zero for it and put
// back after: that is the contract wasi-libc's `cabi_realloc` hook relies
// on, and wasmtime keeps.
int32_t *tsi_wasi_context(void);

// A guest allocation through the component's own `cabi_realloc`, and a
// string or a byte list written into one: the offset and the length land at
// `at`. Nothing is read from the memory after a realloc without asking
// `tsi_wasi_area` again, because a grow replaces the buffer.
int32_t tsi_wasi_galloc(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t align, int64_t size);
void tsi_wasi_put_bytes(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t at, const char *s, int64_t n);
void tsi_wasi_put_str(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t at, const char *s);

// A `datetime` or an `instant`: seconds at zero and nanoseconds at eight,
// sixteen bytes, the same in 0.2 and 0.3.
void tsi_wasi_instant_write(char *p, const struct timespec *ts);

// ------------------------------------------------------------- descriptors

typedef struct TsWasiDesc {
  int host;
  // The path this descriptor was opened as, inside the sandbox, and the real
  // directory it resolves against. Only a preopen has `guest_name`.
  char *guest_name;
  char *real_root;
  int is_preopen;
  int is_dir;
  DIR *dir;
  int64_t dir_cookie;
  int used;
  // What preview 1's `fd_fdstat_set_rights` narrowed this descriptor to. Not
  // enforced by this host, whose sandbox is the preopens table, but reported
  // back: a program that narrows and then reads gets what it asked for
  // rather than what it started with.
  uint64_t rights;
  uint64_t inheriting;
} TsWasiDesc;

// What `WASI.start` settled and the process keeps: the arguments, the
// environment and the preview 1 descriptor table, whose first three entries
// are the host's own standard streams and whose preopens are the sandbox.
typedef struct TsWasiHost {
  int configured;
  int return_on_exit;
  char **argv;
  int argc;
  char **envp;
  int envc;
  TsWasiDesc *fds;
  int nfds;
} TsWasiHost;

// The host, with its standard streams in place: a module reaching WASI with
// no instance built gets these and nothing else, which is the sandbox with
// an empty preopens table rather than a silent failure.
TsWasiHost *tsi_wasi_host(void);
TsWasiDesc *tsi_wasi_fd(int32_t fd);
int32_t tsi_wasi_fd_claim(void);
void tsi_wasi_fd_reserve(int n);
char *tsi_wasi_strdup(const char *s);

// A guest path that would leave its directory: what preview 1 reports as
// `ENOTCAPABLE` and a component as `not-permitted`. Not an errno the host
// has, so it cannot collide with one.
#define TSI_WASI_ESCAPES 100000

// A guest path resolved against a preopened directory, or the errno for
// why not: `EBADF` for a descriptor that is not a directory, `ENOENT` for
// an empty path, `ENAMETOOLONG`, and `TSI_WASI_ESCAPES` for an absolute
// path or a `..` past the root. Refusing those two is the whole of the
// sandbox: `openat` does the rest, and a symbolic link is followed only
// where the caller asked for it.
int tsi_wasi_sandbox(TsWasiDesc *dir, const char *path, size_t len, char *out, size_t cap);

// The same for a path the guest passed as an offset and a length, through
// the trapping accessor: a component's path outside its memory is a trap.
int tsi_wasi_desc_path(TsWasmMemory *m, TsWasiDesc *dir, int32_t ptr, int32_t len, char *out, size_t cap);

#define TSI_WASI_PATH_MAX 4096

// A file's kind off its mode, in the numbering preview 2 and 3 share:
// unknown, block, character, directory, fifo, symbolic link, regular,
// socket.
int tsi_wasi_fs_type(mode_t mode);

// The `O_` flags for an open the guest described, in the vocabulary every
// version shares: what it asked to create, follow, truncate, and how it
// means to use the file.
typedef struct TsWasiOpen {
  int create, directory, exclusive, truncate, follow;
  int read, write, append, nonblock, dsync, sync;
} TsWasiOpen;

int tsi_wasi_open_flags(const TsWasiOpen *o);

// A `new-timestamp` as its three flat words: no-change, now, or an instant.
void tsi_wasi_new_timestamp(struct timespec *ts, int32_t tag, int64_t secs, int32_t nanos);

// ----------------------------------------------------------- clocks, random

int64_t tsi_wasi_now(clockid_t c);
int64_t tsi_wasi_resolution(clockid_t c);
int64_t tsi_wasi_random_u64(void);

// ------------------------------------------------------------ the handles

// A handle is an index into one table, from one, and names its kind as well
// as its slot: a call handed a stream where it wanted a descriptor traps
// rather than reading the wrong union member. Preview 2 and 3 share the
// table, and each adds the kinds its ABI has.
enum {
  TSI_WASI_H_FREE = 0,
  // Preview 2's resources.
  TSI_WASI_H_ERROR, TSI_WASI_H_POLLABLE, TSI_WASI_H_IN, TSI_WASI_H_OUT, TSI_WASI_H_DESC,
  TSI_WASI_H_DIRSTREAM, TSI_WASI_H_TERM_IN, TSI_WASI_H_TERM_OUT, TSI_WASI_H_NETWORK, TSI_WASI_H_TCP,
  TSI_WASI_H_UDP, TSI_WASI_H_DGRAM_IN, TSI_WASI_H_DGRAM_OUT, TSI_WASI_H_RESOLVE,
  // Preview 3's waitables and the rest of its table.
  TSI_WASI_H_SUBTASK, TSI_WASI_H_STREAM_R, TSI_WASI_H_STREAM_W, TSI_WASI_H_FUTURE_R,
  TSI_WASI_H_FUTURE_W, TSI_WASI_H_WSET, TSI_WASI_H_ERRCTX,
  // `wasi:http`'s four resources.
  TSI_WASI_H_FIELDS, TSI_WASI_H_REQUEST, TSI_WASI_H_REQOPTS, TSI_WASI_H_RESPONSE,
};

enum { TSI_WASI_S_NEW, TSI_WASI_S_BOUND, TSI_WASI_S_CONNECTING, TSI_WASI_S_CONNECTED, TSI_WASI_S_LISTENING, TSI_WASI_S_FAILED };
enum { TSI_WASI_OP_NONE, TSI_WASI_OP_BIND, TSI_WASI_OP_CONNECT, TSI_WASI_OP_LISTEN };

// A socket is shared between its handle and the streams over it, so it is
// counted.
typedef struct TsWasiSock {
  int refs;
  int fd;
  int family;
  int state;
  int op;
  int backlog;
  int has_remote;
  int failed;
  // 0.3 hands a socket's bytes out as one stream each way, once.
  int send_taken;
  int recv_taken;
} TsWasiSock;

// Bytes over a descriptor. Reads and writes at `pos`, which advances, for a
// file's stream; otherwise at the descriptor's own cursor, which is a pipe's
// or a socket's.
typedef struct TsWasiStream {
  int fd;
  int owns;
  int positional;
  int64_t pos;
  int append;
  int closed;
  TsWasiSock *sock;
} TsWasiStream;

enum { TSI_WASI_P_FD_IN, TSI_WASI_P_FD_OUT, TSI_WASI_P_CLOCK, TSI_WASI_P_READY, TSI_WASI_P_SOCK };

// Something a guest can wait on: a descriptor's readiness one way, a
// deadline, a socket whose readiness is its state, or nothing to wait for.
typedef struct TsWasiPollable {
  int what;
  int fd;
  int64_t deadline;
  TsWasiSock *sock;
} TsWasiPollable;

typedef struct TsWasiHandle {
  int kind;
  union {
    int err;
    TsWasiPollable poll;
    TsWasiStream stream;
    TsWasiDesc desc;
    DIR *dir;
    TsWasiSock *sock;
    struct {
      struct addrinfo *res;
      struct addrinfo *cur;
    } resolve;
    // Preview 3's kinds keep their state beside the table, since a
    // waitable outlives more than one call.
    void *p3;
  } u;
} TsWasiHandle;

// What `wasi:http`'s unit asks of the 0.3 engine, which knows nothing of
// HTTP: a body the guest writes read into memory, a body the host holds
// produced from memory, a future the guest writes and the host only reads,
// and a call that finishes once the guest has done something only it does.
typedef struct TsWasiBody TsWasiBody;
// The readable end of a stream the guest made, taken by the host and read
// whole into a sink the host keeps until it releases it.
TsWasiBody *tsi_wasi3_take_body(int32_t h);
int tsi_wasi3_body_over(TsWasiBody *b);
const char *tsi_wasi3_body_bytes(TsWasiBody *b, int64_t *len);
void tsi_wasi3_body_release(TsWasiBody *b);
// The `future<result<_, error-code>>` that settles when the host has read
// all of a body it took, and one settled `ok` already.
int32_t tsi_wasi3_body_done_future(TsWasiBody *b);
int32_t tsi_wasi3_resolved_future(void);
// The readable end of a future the guest made, taken by the host; the
// value the guest writes is handed to `on_value` where one is given.
void tsi_wasi3_take_future(int32_t h, void (*on_value)(const char *, int64_t));
// A stream the guest reads bytes the host owns from, which the engine
// frees, and the future that settles once it is over.
void tsi_wasi3_mem_stream(char *bytes, int64_t len, int32_t *stream, int32_t *future);
// A subtask that completes once `ready(ctx)` answers, running `done` with
// the result pointer then: the packed status a host call answers.
int32_t tsi_wasi3_pending(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t ret, int (*ready)(void *),
                          void (*done)(TsWasmMemory *, TsWasiRealloc, int32_t, void *), void *ctx);
// A task started from the host, and the first two values its
// `task.return` carried, if it did.
void tsi_wasi3_task_begin(void);
int tsi_wasi3_task_take(int64_t *first, int64_t *second);

// `wasi:http`'s `send`, with the `fetch` of `wasi3_send.c` handed in, and
// the outcome of one, which is a response or nothing.
typedef struct TsMessage TsMessage;
typedef struct TsHeaders TsHeaders;
typedef struct TsPromise TsPromise;
typedef TsMessage *(*TsWasiHttpFetch)(TsString *url, TsString *method, TsHeaders *headers, TsArray *body);
int32_t tsi_wasi3_http_send(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t req, int32_t ret, TsWasiHttpFetch fetch);
TsMessage *tsi_wasi3_http_settle(TsPromise *p);

int32_t tsi_wasi_handle_new(int kind);
// The handle, or a trap where it is free or of another kind.
TsWasiHandle *tsi_wasi_handle(int32_t h, int kind);
// The slot itself, checked only to exist.
TsWasiHandle *tsi_wasi_handle_at(int32_t h);
int tsi_wasi_handle_kind(int32_t h);
void tsi_wasi_handle_free(int32_t h);

int32_t tsi_wasi_desc_new(int host, int is_dir);

// `advise` by `wasi:filesystem`'s numbering of the advice, answering an
// errno or 0.
int tsi_wasi_fadvise(int host, int64_t offset, int64_t len, int32_t advice);

// ---------------------------------------------------------------- errors

// `wasi:filesystem/types.error-code` and `wasi:sockets/network.error-code`
// by the numbers their enums give them, from the host's errno. The rows
// wasmtime maps are the rows here; 0.3 keeps 0.2's numbering.
int32_t tsi_wasi_fs_code(int e);
int32_t tsi_wasi_net_code(int e);

enum {
  TSI_WASI_NET_INVALID = 3, TSI_WASI_NET_NOT_IN_PROGRESS = 7, TSI_WASI_NET_WOULD_BLOCK = 8,
  TSI_WASI_NET_INVALID_STATE = 9, TSI_WASI_NET_NAME_UNRESOLVABLE = 18, TSI_WASI_NET_TEMPORARY = 19,
  TSI_WASI_NET_PERMANENT = 20,
};

// --------------------------------------------------------------- streams

#define TSI_WASI_STREAM_CHUNK 65536

int32_t tsi_wasi_stream_new(int kind, int fd, int owns, int positional, int64_t pos, int append, TsWasiSock *sock);
void tsi_wasi_stream_drop(int32_t h, int kind);
// Whether the descriptor is ready for `events`, waiting up to `ms`, which
// is forever when negative.
int tsi_wasi_fd_ready(int fd, short events, int ms);
// Up to `n` bytes into `buf`: the count, zero where nothing is ready and
// the caller did not ask to wait, -1 at the end of the stream, and -2 with
// `err` set where the read failed.
int64_t tsi_wasi_stream_read(TsWasiStream *s, char *buf, int64_t n, int block, int *err);
// As many of the `n` bytes as one write takes, without waiting: the count,
// zero where the descriptor would block, or -errno.
int64_t tsi_wasi_stream_write_some(TsWasiStream *s, const char *p, int64_t n);
// The whole of `p`, which for a socket or a pipe may take more than one
// write and a wait between them. The errno, or zero.
int tsi_wasi_stream_write(TsWasiStream *s, const char *p, int64_t n);
// One buffer of a chunk's size the host reads into before copying out.
char *tsi_wasi_scratch(void);

// ------------------------------------------------------------- pollables

int32_t tsi_wasi_pollable_fd(int what, int fd);
int32_t tsi_wasi_pollable_clock(int64_t deadline);
int32_t tsi_wasi_pollable_ready(void);
int32_t tsi_wasi_pollable_sock(TsWasiSock *s);
// Which of these pollables are ready, waiting until at least one is where
// `block` is set. Answers the count and fills `ready` with their indices.
int32_t tsi_wasi_poll_many(const int32_t *handles, int32_t n, int32_t *ready, int block);

// --------------------------------------------------------------- sockets

TsWasiSock *tsi_wasi_sock_new(int fd, int family);
void tsi_wasi_sock_ref(TsWasiSock *s);
void tsi_wasi_sock_unref(TsWasiSock *s);

// An `ip-socket-address` as the flat twelve words a parameter passes it
// in: the discriminant, then the port and the four bytes of a v4 address,
// or the port, the flow, the eight halves and the scope of a v6. Answers
// the family, or -1 for a discriminant that is neither.
int tsi_wasi_addr_from_flat(const int32_t *a, TsSockAddr *out, socklen_t *len);
// The same address read off memory, where it is thirty-two bytes aligned
// to four: the discriminant, then the case at four.
int tsi_wasi_addr_from_mem(const char *p, TsSockAddr *out, socklen_t *len);
// And written there.
void tsi_wasi_addr_write(char *p, const TsSockAddr *sa);
// An `ip-address`, eighteen bytes aligned to two: the discriminant, then
// the bytes at two.
void tsi_wasi_ip_write(char *p, const TsSockAddr *sa);

// Each answers a network error code, zero for success. The host's socket is
// non-blocking throughout; what blocks is the adapter's business.
int32_t tsi_wasi_socket_open(int32_t family, int type, int *fd_out);
int32_t tsi_wasi_sock_bind(TsWasiSock *s, const TsSockAddr *sa, socklen_t len);
int32_t tsi_wasi_sock_connect(TsWasiSock *s, const TsSockAddr *sa, socklen_t len);
// Once the socket is writable: what the connection came to.
int32_t tsi_wasi_sock_connect_result(TsWasiSock *s);
int32_t tsi_wasi_sock_listen(TsWasiSock *s);
// A connection, or `would-block` where none is waiting.
int32_t tsi_wasi_sock_accept(TsWasiSock *s, TsWasiSock **out);
int32_t tsi_wasi_sock_address(TsWasiSock *s, int peer, TsSockAddr *out);
int32_t tsi_wasi_sock_shutdown(TsWasiSock *s, int how);
int32_t tsi_wasi_sockopt_get(TsWasiSock *s, int level, int name, int *v);
int32_t tsi_wasi_sockopt_set(TsWasiSock *s, int level, int name, int64_t v);
int32_t tsi_wasi_sock_backlog(TsWasiSock *s, int64_t value);
int32_t tsi_wasi_sock_hop_limit(TsWasiSock *s, int *v);
int32_t tsi_wasi_sock_set_hop_limit(TsWasiSock *s, int32_t value);
int32_t tsi_wasi_sock_buffer(TsWasiSock *s, int name, int64_t *v);
int32_t tsi_wasi_sock_set_buffer(TsWasiSock *s, int name, int64_t value);
// A UDP socket associated with `sa`, or dissociated where it is NULL.
int32_t tsi_wasi_udp_associate(TsWasiSock *s, const TsSockAddr *sa, socklen_t len);
// One datagram: its length with `from` filled, zero where none is waiting,
// or -errno.
int64_t tsi_wasi_udp_recv(TsWasiSock *s, char *buf, size_t cap, TsSockAddr *from);
// One datagram sent: its length, zero where the socket would block, or
// -errno. A socket with an association takes no other address; one without
// takes nothing else.
int64_t tsi_wasi_udp_send(TsWasiSock *s, const char *p, size_t n, const TsSockAddr *to, socklen_t len);
// The resolver, on this thread: an error code, or zero with `out` set.
int32_t tsi_wasi_resolve(const char *name, size_t len, struct addrinfo **out);

#ifdef TCP_KEEPIDLE
#define TSI_WASI_TCP_KEEPIDLE TCP_KEEPIDLE
#else
#define TSI_WASI_TCP_KEEPIDLE TCP_KEEPALIVE
#endif

// Keep-alive times cross as nanoseconds and the option takes seconds, so
// a value is rounded up to the second and never to zero.
static inline int64_t tsi_wasi_to_seconds(int64_t ns) {
  int64_t s = (ns + 999999999) / 1000000000;
  return s < 1 ? 1 : s;
}

#endif
