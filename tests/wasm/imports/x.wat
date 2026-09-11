(module
  (import "./env.ts" "log" (func $log (param i32)))
  (import "./env.ts" "scale" (func $scale (param f64) (result f64)))
  (import "./env.ts" "memory" (memory 1))
  (func (export "run") (param i32) (result f64)
    (call $log (local.get 0))
    (i32.store (i32.const 8) (i32.add (local.get 0) (i32.const 100)))
    (call $scale (f64.convert_i32_s (i32.load (i32.const 8))))))
