(module
  ;; The async half of the canonical ABI, exercised by hand: a subtask on a
  ;; timer waited through a waitable set, a stream and a future between two
  ;; ends this module holds both of, a cancelled read, and an error context.
  ;; Each check writes one letter; the line goes out through stdout's stream.
  (import "wasi:clocks/monotonic-clock@0.3.0" "now" (func $now (result i64)))
  (import "wasi:clocks/monotonic-clock@0.3.0" "[async-lower]wait-for" (func $wait_for (param i64) (result i32)))
  (import "$root" "[waitable-set-new]" (func $set_new (result i32)))
  (import "$root" "[waitable-set-wait]" (func $set_wait (param i32 i32) (result i32)))
  (import "$root" "[waitable-set-poll]" (func $set_poll (param i32 i32) (result i32)))
  (import "$root" "[waitable-set-drop]" (func $set_drop (param i32)))
  (import "$root" "[waitable-join]" (func $join (param i32 i32)))
  (import "$root" "[subtask-drop]" (func $subtask_drop (param i32)))
  (import "$root" "[error-context-new-utf8]" (func $err_new (param i32 i32) (result i32)))
  (import "$root" "[error-context-debug-message-utf8]" (func $err_message (param i32 i32)))
  (import "$root" "[error-context-drop]" (func $err_drop (param i32)))
  (import "$root" "[thread-yield]" (func $yield (result i32)))
  (import "wasi:cli/stdout@0.3.0" "write-via-stream" (func $write_via (param i32) (result i32)))
  (import "wasi:cli/stdout@0.3.0" "[stream-new-0]write-via-stream" (func $stream_new (result i64)))
  (import "wasi:cli/stdout@0.3.0" "[async-lower][stream-read-0]write-via-stream" (func $stream_read (param i32 i32 i32) (result i32)))
  (import "wasi:cli/stdout@0.3.0" "[async-lower][stream-write-0]write-via-stream" (func $stream_write (param i32 i32 i32) (result i32)))
  (import "wasi:cli/stdout@0.3.0" "[stream-cancel-read-0]write-via-stream" (func $cancel_read (param i32) (result i32)))
  (import "wasi:cli/stdout@0.3.0" "[stream-drop-readable-0]write-via-stream" (func $drop_readable (param i32)))
  (import "wasi:cli/stdout@0.3.0" "[stream-drop-writable-0]write-via-stream" (func $drop_writable (param i32)))
  (import "wasi:cli/stdout@0.3.0" "[future-new-1]write-via-stream" (func $future_new (result i64)))
  (import "wasi:cli/stdout@0.3.0" "[async-lower][future-read-1]write-via-stream" (func $future_read (param i32 i32) (result i32)))
  (import "wasi:cli/stdout@0.3.0" "[async-lower][future-write-1]write-via-stream" (func $future_write (param i32 i32) (result i32)))
  (import "wasi:cli/stdout@0.3.0" "[future-drop-readable-1]write-via-stream" (func $future_drop_readable (param i32)))
  (import "wasi:cli/stdout@0.3.0" "[future-drop-writable-1]write-via-stream" (func $future_drop_writable (param i32)))
  (memory (export "memory") 1)
  ;; the letters at 64, the payload at 128, an event's two words at 256, a message at 512
  (data (i32.const 128) "hello")
  (data (i32.const 512) "an error context's message")
  (global $letters (mut i32) (i32.const 64))
  (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32) (i32.const 4096))
  (func $mark (param $c i32)
    (i32.store8 (global.get $letters) (local.get $c))
    (global.set $letters (i32.add (global.get $letters) (i32.const 1))))
  (func $lo (param $pair i64) (result i32) (i32.wrap_i64 (local.get $pair)))
  (func $hi (param $pair i64) (result i32) (i32.wrap_i64 (i64.shr_u (local.get $pair) (i64.const 32))))

  ;; A: a timer subtask, STARTED, joined to a set, waited: the SUBTASK event
  ;; with RETURNED, and the clock has moved past the deadline.
  (func $timer
    (local $status i32) (local $set i32) (local $t0 i64) (local $ev i32)
    (local.set $t0 (call $now))
    (local.set $status (call $wait_for (i64.const 20000000)))
    (if (i32.ne (i32.and (local.get $status) (i32.const 15)) (i32.const 1)) (then (return (call $mark (i32.const 120)))))
    (local.set $set (call $set_new))
    (call $join (i32.shr_u (local.get $status) (i32.const 4)) (local.get $set))
    (local.set $ev (call $set_wait (local.get $set) (i32.const 256)))
    (call $join (i32.shr_u (local.get $status) (i32.const 4)) (i32.const 0))
    (call $subtask_drop (i32.shr_u (local.get $status) (i32.const 4)))
    (call $set_drop (local.get $set))
    (if (i32.and (i32.and (i32.eq (local.get $ev) (i32.const 1)) (i32.eq (i32.load (i32.const 260)) (i32.const 2)))
                 (i64.ge_s (i64.sub (call $now) (local.get $t0)) (i64.const 20000000)))
      (then (call $mark (i32.const 65)))
      (else (call $mark (i32.const 120)))))

  ;; B: a stream both ends of which are this module's: a write with no reader
  ;; blocks, a read rendezvous with it and completes both, the writer's
  ;; event arriving through a set.
  (func $rendezvous
    (local $pair i64) (local $r i32) (local $w i32) (local $st i32) (local $set i32) (local $ev i32)
    (local.set $pair (call $stream_new))
    (local.set $r (call $lo (local.get $pair)))
    (local.set $w (call $hi (local.get $pair)))
    (local.set $st (call $stream_write (local.get $w) (i32.const 128) (i32.const 5)))
    (if (i32.ne (local.get $st) (i32.const -1)) (then (return (call $mark (i32.const 120)))))
    (local.set $st (call $stream_read (local.get $r) (i32.const 1024) (i32.const 8)))
    (if (i32.ne (local.get $st) (i32.const 80)) (then (return (call $mark (i32.const 120)))))
    (if (i32.ne (i32.load8_u (i32.const 1028)) (i32.const 111)) (then (return (call $mark (i32.const 120)))))
    (local.set $set (call $set_new))
    (call $join (local.get $w) (local.get $set))
    (local.set $ev (call $set_wait (local.get $set) (i32.const 256)))
    (call $join (local.get $w) (i32.const 0))
    (call $set_drop (local.get $set))
    (if (i32.and (i32.eq (local.get $ev) (i32.const 3)) (i32.eq (i32.load (i32.const 260)) (i32.const 80)))
      (then (call $mark (i32.const 66)))
      (else (call $mark (i32.const 120))))
    (call $drop_readable (local.get $r))
    (call $drop_writable (local.get $w)))

  ;; C: a pending read cancelled, then a read against a dropped writer.
  (func $cancel
    (local $pair i64) (local $r i32) (local $w i32) (local $st i32)
    (local.set $pair (call $stream_new))
    (local.set $r (call $lo (local.get $pair)))
    (local.set $w (call $hi (local.get $pair)))
    (local.set $st (call $stream_read (local.get $r) (i32.const 1024) (i32.const 8)))
    (if (i32.ne (local.get $st) (i32.const -1)) (then (return (call $mark (i32.const 120)))))
    (local.set $st (call $cancel_read (local.get $r)))
    (if (i32.ne (local.get $st) (i32.const 2)) (then (return (call $mark (i32.const 120)))))
    (call $drop_writable (local.get $w))
    (local.set $st (call $stream_read (local.get $r) (i32.const 1024) (i32.const 8)))
    (if (i32.eq (local.get $st) (i32.const 1))
      (then (call $mark (i32.const 67)))
      (else (call $mark (i32.const 120))))
    (call $drop_readable (local.get $r)))

  ;; D: a future whose reader is gone before the write: the write answers
  ;; dropped, and a read of the pending kind answers blocked until then.
  ;; The value itself never crosses, since the ABI forbids a value that is
  ;; not a number between two ends of one instance, as wasmtime does.
  (func $future
    (local $pair i64) (local $r i32) (local $w i32) (local $st i32)
    (local.set $pair (call $future_new))
    (local.set $r (call $lo (local.get $pair)))
    (local.set $w (call $hi (local.get $pair)))
    (call $future_drop_readable (local.get $r))
    (i32.store8 (i32.const 2048) (i32.const 1))
    (local.set $st (call $future_write (local.get $w) (i32.const 2048)))
    (if (i32.eq (local.get $st) (i32.const 1))
      (then (call $mark (i32.const 68)))
      (else (call $mark (i32.const 120))))
    (call $future_drop_writable (local.get $w)))

  ;; E: an error context carries its message back.
  (func $context
    (local $h i32)
    (local.set $h (call $err_new (i32.const 512) (i32.const 26)))
    (call $err_message (local.get $h) (i32.const 3072))
    (if (i32.and (i32.eq (i32.load (i32.const 3076)) (i32.const 26))
                 (i32.eq (i32.load8_u (i32.load (i32.const 3072))) (i32.const 97)))
      (then (call $mark (i32.const 69)))
      (else (call $mark (i32.const 120))))
    (call $err_drop (local.get $h))
    (drop (call $yield)))

  (func (export "wasi:cli/run@0.3.0#run") (result i32)
    (local $pair i64) (local $future i32) (local $st i32)
    (call $timer)
    (call $rendezvous)
    (call $cancel)
    (call $future)
    (call $context)
    (i32.store8 (global.get $letters) (i32.const 10))
    (local.set $pair (call $stream_new))
    (local.set $future (call $write_via (call $lo (local.get $pair))))
    (local.set $st (call $stream_write (call $hi (local.get $pair)) (i32.const 64) (i32.sub (i32.add (global.get $letters) (i32.const 1)) (i32.const 64))))
    (call $drop_writable (call $hi (local.get $pair)))
    (local.set $st (call $future_read (local.get $future) (i32.const 4000)))
    (call $future_drop_readable (local.get $future))
    (i32.load8_u (i32.const 4000))))
