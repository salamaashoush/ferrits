// What the loop needs from `node:stream`'s own shapes, which is one source and
// nothing else.
//
// A `Readable` over a pipe is watched rather than read: `FileSource` in
// `nodestream.c` submits a `pread` to the pool and a pipe cannot answer one, so
// its source is registered with the poller instead. The poller routes by the
// `kind` in the first eight bytes of a tag, so it has to be able to name these
// three without knowing anything else about one, exactly as `readline.h` says
// of the interface there.
#ifndef TS_NODESTREAM_H
#define TS_NODESTREAM_H

#include "rt.h"

void tsi_pipe_source_dup(void *p);
void tsi_pipe_source_drop(void *p);
void tsi_pipe_source_ready(void *tag, int32_t what);

typedef struct TsReadable TsReadable;
typedef struct TsNodeWritable TsNodeWritable;

// The counting pairs, for a caller holding one of these across a turn.
void ts_readable_dup(void *p);
void ts_readable_drop(void *p);
void ts_node_writable_dup(void *p);
void ts_node_writable_drop(void *p);

// A `Readable` over a descriptor the loop watches, which is the shape a child's
// output has. The descriptor is the stream's from here: it goes back when the
// stream ends, is cancelled, or is let go.
//
// `ended` is told once, wherever the end came from, because a `ChildProcess`
// emits its `close` when the child has been reaped *and* both of its output
// streams have ended, and those are two moments rather than one.
TsReadable *tsi_readable_over_pipe(int fd, void (*ended)(void *ctx), void *ctx);

// A `Writable` over a descriptor somebody else opened, which is a child's
// standard input.
TsNodeWritable *tsi_writable_over_fd(int fd);

// node's `Duplex` over a readable stream and a writable one, both handed
// over. `kind` is the maker's own, so the object says what it is.
//
// The maker is whatever moves bytes from one half to the other. `stop` is the
// stream destroyed: nothing more may be pushed, and what was waiting to be
// written is given up, a close that was waiting included. `gone` is the last
// reference let go, for a maker holding a pointer back.
typedef struct TsDuplex TsDuplex;
typedef struct {
  void (*stop)(void *maker);
  void (*gone)(void *maker);
} TsDuplexMaker;
struct TsStream;
struct TsWritable;
TsDuplex *tsi_duplex_new(int32_t kind, struct TsStream *out, struct TsWritable *in,
                         void *maker, const TsDuplexMaker *made);
void *tsi_duplex_maker(TsDuplex *d);
void ts_duplex_dup(void *p);
void ts_duplex_drop(void *p);
// A listener for the read half's `end`, which a maker with a callback to run
// there registers as a program would.
void ts_duplex_on_end(TsDuplex *d, void *cb, double mode, const TsElemOps *ops);
// The write half finished, and has nothing left waiting.
void tsi_duplex_finished(TsDuplex *d);
void tsi_duplex_drained(TsDuplex *d);
// The stream failed with `err`, borrowed, or was given up with none.
void ts_duplex_destroy(TsDuplex *d, void *err);

// What the loop needs from `child.c`: the reaper is a tag like any other, and
// `deliver` routes to it by kind.
void tsi_child_reap(void *tag, int32_t what);

#endif
