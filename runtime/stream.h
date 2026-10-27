// The Streams Standard: what a reader takes out, what a writer puts in, and
// the transform that is one of each back to back.
//
// What makes a `ReadableStream` a stream rather than a queue with a promise on
// it is that the source is told to stop. `want(source, 0)` when what is queued
// reaches the mark and `want(source, 1)` when a reader has taken it back below;
// for an HTTP body that is `http_arm`, so a consumer that stops reading stops
// the reads and a client that keeps sending fills a socket buffer rather than
// this process. Without that a stream over a connection is a buffer that grows
// until something dies.
//
// The writable half is the same argument from the other end. A sink is asked
// for one chunk at a time and `desiredSize` is what says whether it wants
// another, which is what `pipeTo` reads between two reads.
#ifndef TS_STREAM_H
#define TS_STREAM_H

#include "rt.h"

typedef struct TsStream TsStream;
typedef struct TsReader TsReader;
typedef struct TsWritable TsWritable;
typedef struct TsWriter TsWriter;
typedef struct TsTransform TsTransform;
typedef struct TsPromise TsPromise;

// The counting pairs, which `rc.rs` names for each of these types and which a
// promise settling with one is given.
void ts_stream_dup(void *s);
void ts_stream_drop(void *s);
extern const TsElemOps ts_elem_stream;
void ts_reader_dup(void *r);
void ts_reader_drop(void *r);
extern const TsElemOps ts_elem_reader;
void ts_writable_dup(void *w);
void ts_writable_drop(void *w);

// The cycle collector's view of a stream over a program's source or sink:
// whether it holds that object's functions, what they are, what it lets go
// of once proved unreachable, and its block. `runtime/cycle.c`.
int32_t tsi_stream_traced(const void *s);
void tsi_stream_trace(void *s, TsTrace *t);
void tsi_stream_release(void *s);
void tsi_stream_free(void *s);
int32_t tsi_writable_traced(const void *w);
void tsi_writable_trace(void *w, TsTrace *t);
void tsi_writable_release(void *w);
void tsi_writable_free(void *w);
extern const TsElemOps ts_elem_writable;
void ts_writer_dup(void *w);
void ts_writer_drop(void *w);
extern const TsElemOps ts_elem_writer;
void ts_transform_dup(void *t);
void ts_transform_drop(void *t);
extern const TsElemOps ts_elem_transform;

// What a source has to answer. `want` is how the consumer's appetite reaches
// whatever is producing, and `cancel` is the consumer saying it will not read
// the rest.
typedef struct {
  void (*want)(void *source, int on);
  // Answers the promise the cancel settles with, or NULL where there is
  // nothing to wait for. A `tee` is the one that needs the option: the
  // standard settles a branch's cancel only once *both* branches have given
  // up, because until then the source is still being read on the other one's
  // behalf, and node hangs on `await branch.cancel()` for exactly that reason.
  TsPromise *(*cancel)(void *source);
} TsStreamSource;

// A stream the runtime fills. The source is borrowed rather than counted,
// because the other direction is already counted: the thing producing the
// bytes holds the stream, and it calls `tsi_stream_detach` before it goes.
// Counting both ways would be a cycle neither end could break.
TsStream *tsi_stream_new(void *source, const TsStreamSource *ops, int64_t mark);

// The same, for a source that has not started: the first read is what tells it
// to, where `tsi_stream_new`'s source is already producing.
TsStream *tsi_stream_new_idle(void *source, const TsStreamSource *ops,
                              int64_t mark);

// The same, for a stream whose chunks are not bytes. A `TextDecoderStream`
// reads out as a `ReadableStream<string>`, so the promise a read answers has to
// be given the counting pair for a string rather than for an array: the value
// is the promise's until it is dropped, and a promise given the wrong pair
// releases through the wrong destructor.
TsStream *tsi_stream_new_of(void *source, const TsStreamSource *ops,
                            int64_t mark, const TsElemOps *chunk_ops);

// Something the stream keeps alive for as long as it exists, released when it
// is dropped whatever state it reached. `source` cannot serve: it is borrowed
// and cleared the moment the source is finished with, and a `tee` needs the
// machinery reading behind its two branches to outlive both of their closings.
void tsi_stream_hold(TsStream *s, void *holder, void (*drop)(void *holder));

// More bytes, copied, because the buffer they are in belongs to the loop and
// the next read overwrites it. Answers zero when the stream will not take
// them, which is a stream the consumer has cancelled.
int tsi_stream_push(TsStream *s, const char *p, int64_t n);

// A chunk that is already a counted value, whose reference is handed over
// rather than lent. `size` is what it counts against the mark: bytes for a
// byte stream, and one for a stream of anything else.
int tsi_stream_push_value(TsStream *s, void *v, int64_t size);

void tsi_stream_close(TsStream *s);
// The stream failed, with an `Error` made from this sentence as the reason:
// every read still waiting and every later one rejects with that one object.
// A stream a program made is failed with whatever value its source hands
// `controller.error` instead.
void tsi_stream_fail(TsStream *s, const char *message);
// The same with the reason itself, the reference handed over with the pair
// that counts it. A stream over a generator fails with what the generator
// threw, which is a value a program wrote and need not be an `Error`.
void tsi_stream_fail_with(TsStream *s, void *value, const TsElemOps *ops);
// The consumer giving up with a reason, which is `destroy(error)` on node's
// shape: the source is told to stop as a cancel tells it, and every read
// waiting and every later one rejects with the reason where a cancel would
// have ended them. The reference is handed over.
void tsi_stream_abort(TsStream *s, void *value, const TsElemOps *ops);

// The source is going away and can be told nothing more.
void tsi_stream_detach(TsStream *s);

// Whether anything has been taken out of it or given up on, which is what the
// standard calls a disturbed body and what `bodyUsed` answers.
int tsi_stream_disturbed(TsStream *s);

// Everything it is holding, in one `malloc` buffer, for a reader that has to
// answer now. NULL for a stream whose source has not finished: that one has
// nothing to say yet.
char *tsi_stream_take_all(TsStream *s, int64_t *n);

// Whether the call above has the whole answer: a stream of bytes whose source
// finished without failing. One still being filled, one that failed and one
// whose chunks are strings are read a chunk at a time instead, because the
// first has more coming, the second has a reason to hand over, and the third
// is refused at the chunk that shows it.
int tsi_stream_whole(const TsStream *s);
// Whether it ran out: closed, and everything it held read.
int tsi_stream_ended(const TsStream *s);
// How much it holds before it stops asking its source for more, for a stream
// whose maker learns the mark after making it.
void tsi_stream_set_mark(TsStream *s, int64_t mark);
// What it is holding, let go unread, the stream itself left as it was: a read
// after this waits where one before it would have been handed a chunk.
void tsi_stream_discard(TsStream *s);
int tsi_stream_of_strings(const TsStream *s);

// The consumer giving up, which is what tells whatever is filling the stream
// to stop rather than leaving it feeding one nobody drains. Answers the
// promise the cancel settles with.
TsPromise *ts_stream_cancel(TsStream *s);

// One step and the question about whether it ended, which compiled code
// reaches through the table and the HTTP server reaches from here: a response
// whose body is a stream is written by pulling it a chunk at a time.
TsPromise *ts_stream_read(TsStream *s);
int32_t ts_stream_read_done(TsPromise *p);

// The lock a consumer holds for as long as it is the one reading. Taking one
// that is held throws, so a caller that must not asks first.
int32_t ts_stream_locked(TsStream *s);
void ts_stream_lock(TsStream *s);
void ts_stream_unlock(TsStream *s);

// What is queued and not yet read, in whatever the mark counts: bytes for a
// byte stream. `ServerSentEvents.bufferedAmount` is what asks, which is the
// same question `WebSocket.bufferedAmount` answers one layer down.
int64_t tsi_stream_queued(const TsStream *s);

// Whether the consumer has room for more. The source asks before it reads
// again, and `want` is how it is told the answer changed while it was not
// asking.
int tsi_stream_wants(TsStream *s);

// What a sink has to answer, for a writable the runtime owns rather than one a
// program wrote. A transform is the only one today: its writable half writes
// into its readable half.
//
// `write` borrows the chunk: `tsi_writable_write` drops it as soon as the sink
// returns, so a sink that keeps one past the call takes a reference of its
// own. Answering zero fails the stream, which is what a transform whose
// readable has been cancelled does.
typedef struct {
  int (*write)(void *sink, void *chunk);
  // Whether the close is finished. A sink whose writes land on a pool thread
  // has not written the last of them when it is asked, and says so by
  // answering zero and calling `tsi_writable_closed` once it has: the standard
  // settles `writer.close()` when the sink's close algorithm completes, and a
  // file sink that answered before its bytes were on disk made an awaited
  // `close()` followed by a `readFileSync` read nothing.
  int (*close)(void *sink);
  // The stream failed and the sink is told. What it failed with is the
  // writable's to keep, a value and not a sentence, so nothing is handed over
  // here.
  void (*abort)(void *sink);
  // How much the sink has room for, which is what `desiredSize` and the pause
  // between two reads of a `pipeTo` both read.
  int (*wants)(void *sink);
} TsWritableSink;

TsWritable *tsi_writable_new(void *sink, const TsWritableSink *ops,
                             const TsElemOps *chunk_ops);

// The sink has room again, said from outside: a sink whose writes finish on
// another thread is what needs it, nothing inside `stream.c` knowing when one
// lands. A parked write and a `pipeTo` are what it restarts.
void tsi_writable_room(TsWritable *w);

// The sink is the writable's to free, which is the same seam
// `tsi_stream_hold` is on the readable side.
void tsi_writable_hold(TsWritable *w, void (*sink_drop)(void *sink));

// One chunk into a writable, the reference handed over. Answers zero when the
// stream would not take it, which is one that is closed, errored or aborted.
int tsi_writable_write(TsWritable *w, void *chunk);
void tsi_writable_finish(TsWritable *w);

// The sink's close has finished, for one that answered zero above. `why` is
// what it failed with, or NULL where it did not. Idempotent, so a sink that
// finished inside the call that asked it to may say so twice.
void tsi_writable_closed(TsWritable *w, const char *why);
void tsi_writable_fail(TsWritable *w, const char *why);
int tsi_writable_wants(TsWritable *w);

// `pipeTo`, which paces the reads against the writes: the next chunk is read
// only once the sink has taken the last one. Answers the promise that settles
// when the source runs out or either end fails.
TsPromise *ts_stream_pipe_to(TsStream *s, TsWritable *w);

// The two halves of a transform, borrowed. `pipeThrough` hands the readable
// back and pipes into the writable, which is the whole of what it is.
TsStream *tsi_transform_readable(TsTransform *t);
TsWritable *tsi_transform_writable(TsTransform *t);

// A transform whose steps are somebody else's, for a codec that is bytes in
// and bytes out.
//
// `CompressionStream` is the one, and this is what keeps zlib off the path of
// every program that touches a stream: `stream.c` names nothing in `zlib.c`
// and `zlib.c` builds the transform through here, which is the same rule
// `net.h`'s tables keep for the record layer.
//
// `step` and `finish` answer a `TsArray` of bytes the transform then owns, or
// null having set `why`; either may answer an empty array, which is enqueued
// as nothing at all.
//
// `why` is copied, so a buffer the codec fills is as good as a literal. It
// used to have to outlive the stream, and two of the callers on the file side
// failed one with a message on their own frame; the copy is what removed the
// rule rather than another caller obeying it.
typedef struct TsCodecOps {
  TsArray *(*step)(void *ctx, const TsArray *in, const char **why);
  TsArray *(*finish)(void *ctx, const char **why);
  void (*drop)(void *ctx);
} TsCodecOps;

TsTransform *tsi_transform_new_codec(const TsCodecOps *ops, void *ctx);

#endif
