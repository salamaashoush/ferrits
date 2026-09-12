;; A shared memory and `wasi.thread-spawn`: `run` spawns `n` threads, each
;; adding its argument into the word at 0 and counting itself into the word
;; at 4, then parks on that word until every thread has counted.
(module
  (import "env" "memory" (memory 1 1 shared))
  (import "wasi" "thread-spawn" (func $spawn (param i32) (result i32)))
  (func (export "wasi_thread_start") (param $tid i32) (param $arg i32)
    (drop (i32.atomic.rmw.add (i32.const 0) (local.get $arg)))
    (drop (i32.atomic.rmw.add (i32.const 4) (i32.const 1)))
    (drop (memory.atomic.notify (i32.const 4) (i32.const 1))))
  (func (export "run") (param $n i32) (result i32)
    (local $i i32) (local $seen i32)
    (i32.atomic.store (i32.const 0) (i32.const 0))
    (i32.atomic.store (i32.const 4) (i32.const 0))
    (loop $spawning
      (if (i32.lt_s (call $spawn (i32.add (local.get $i) (i32.const 1))) (i32.const 1))
        (then (return (i32.const -1))))
      (local.set $i (i32.add (local.get $i) (i32.const 1)))
      (br_if $spawning (i32.lt_u (local.get $i) (local.get $n))))
    (loop $waiting
      (local.set $seen (i32.atomic.load (i32.const 4)))
      (if (i32.ne (local.get $seen) (local.get $n))
        (then
          (drop (memory.atomic.wait32 (i32.const 4) (local.get $seen) (i64.const -1)))
          (br $waiting))))
    (i32.atomic.load (i32.const 0))))
