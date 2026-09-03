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

// What the loop needs from `child.c`: the reaper is a tag like any other, and
// `deliver` routes to it by kind.
void tsi_child_reap(void *tag, int32_t what);

#endif
