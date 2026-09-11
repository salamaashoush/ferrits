(module
  (type $f (func (result i32)))
  (table $t i64 1 funcref)
  (elem (i64.const 0) $one)
  (func $one (result i32) (i32.const 1))
  (func (export "size") (result i64) (table.size $t))
  (func (export "grow") (param i64) (result i64) (table.grow $t (ref.func $one) (local.get 0)))
  (func (export "call") (param i64) (result i32) (call_indirect $t (type $f) (local.get 0))))
