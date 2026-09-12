(module
  (func (export "pair") (param i32) (result i32 f64)
    (local.get 0)
    (f64.div (f64.convert_i32_s (local.get 0)) (f64.const 2)))
  (func (export "three") (result i64 i32 f32)
    (i64.const -5) (i32.const 7) (f32.const 1.5))
  (func (export "swap") (param f64 f64) (result f64 f64)
    (local.get 1) (local.get 0)))
