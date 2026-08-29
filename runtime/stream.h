// `ReadableStream`, and the queue is not what makes it one.
//
// What makes it a stream rather than a queue with a promise on it is that the
// source is told to stop. `want(source, 0)` when what is queued reaches the
// mark and `want(source, 1)` when a reader has taken it back below; for an
// HTTP body that is `http_arm`, so a consumer that stops reading stops the
// reads and a client that keeps sending fills a socket buffer rather than this
// process. Without that a stream over a connection is a buffer that grows
// until something dies.
#ifndef TS_STREAM_H
#define TS_STREAM_H

#include "rt.h"

typedef struct TsStream TsStream;
typedef struct TsReader TsReader;
typedef struct TsPromise TsPromise;

// The counting pair, which `rc.rs` names for a `ReadableStream`, and the table
// a promise settling with one is given.
void ts_stream_dup(void *s);
void ts_stream_drop(void *s);
extern const TsElemOps ts_elem_stream;
void ts_reader_dup(void *r);
void ts_reader_drop(void *r);
extern const TsElemOps ts_elem_reader;

// What a source has to answer. `want` is how the consumer's appetite reaches
// whatever is producing, and `cancel` is the consumer saying it will not read
// the rest.
typedef struct {
  void (*want)(void *source, int on);
  void (*cancel)(void *source);
} TsStreamSource;

// A stream the runtime fills. The source is borrowed rather than counted,
// because the other direction is already counted: the thing producing the
// bytes holds the stream, and it calls `tsi_stream_detach` before it goes.
// Counting both ways would be a cycle neither end could break.
TsStream *tsi_stream_new(void *source, const TsStreamSource *ops, int64_t mark);

// More bytes, copied, because the buffer they are in belongs to the loop and
// the next read overwrites it. Answers zero when the stream will not take
// them, which is a stream the consumer has cancelled.
int tsi_stream_push(TsStream *s, const char *p, int64_t n);
void tsi_stream_close(TsStream *s);
void tsi_stream_fail(TsStream *s, const char *message);

// The source is going away and can be told nothing more.
void tsi_stream_detach(TsStream *s);

// Whether anything has been taken out of it or given up on, which is what the
// standard calls a disturbed body and what `bodyUsed` answers.
int tsi_stream_disturbed(TsStream *s);

// Everything it is holding, in one `malloc` buffer, for a reader that has to
// answer now. NULL for a stream whose source has not finished: that one has
// nothing to say yet.
char *tsi_stream_take_all(TsStream *s, int64_t *n);

// One step and the question about whether it ended, which compiled code
// reaches through the table and the HTTP server reaches from here: a response
// whose body is a stream is written by pulling it a chunk at a time.
TsPromise *ts_stream_read(TsStream *s);
int32_t ts_stream_read_done(TsPromise *p);

// Whether the consumer has room for more. The source asks before it reads
// again, and `want` is how it is told the answer changed while it was not
// asking.
int tsi_stream_wants(TsStream *s);

#endif
