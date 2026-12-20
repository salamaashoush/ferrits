/**
 * Transparent C/C++ ABI type aliases for native package `.d.ts` declarations.
 *
 * Every alias is 100% standard TypeScript so `tsc` and editors type-check
 * calls with full parameter names, JSDoc, and zero cast noise, while `ferrits`
 * reads the alias names from native `.d.ts` declarations to lower direct
 * zero-overhead LLVM `call @sym` instructions.
 */
declare module "ferrits:native" {
  // Fixed-width scalar C types (all cross in registers with zero boxing).
  export type i8 = number;
  export type u8 = number;
  export type i16 = number;
  export type u16 = number;
  export type i32 = number;
  export type u32 = number;
  /** Unboxed 64-bit integer passed in a GPR as a JS `number` (safe integer / handle / packed color). */
  export type i53 = number;
  export type i64 = bigint;
  export type u64 = bigint;
  export type isize = bigint;
  export type usize = bigint;
  export type f32 = number;
  export type f64 = number;
  export type bool = boolean;
  /** Raw C `void *` pointer (`bigint | null`). */
  export type raw_ptr = bigint | null;

  /** Borrowed NUL-terminated `const char *` (zero-copy for literals & flat strings). */
  export type cstr = string;

  /**
   * Zero-copy borrowed TypedArray slice.
   * Expands at the C ABI boundary to two portable scalar args `(T *ptr, size_t len)`
   * with `ptr == NULL` whenever `len == 0`.
   */
  export type u8_slice = Uint8Array;
  export type i8_slice = Int8Array;
  export type u16_slice = Uint16Array;
  export type i16_slice = Int16Array;
  export type u32_slice = Uint32Array;
  export type i32_slice = Int32Array;
  export type u64_slice = BigUint64Array;
  export type i64_slice = BigInt64Array;
  export type f32_slice = Float32Array;
  export type f64_slice = Float64Array;

  // Managed `<ferrits.h>` opaque handle types (borrowed in, owned +1 RC out).
  export type ts_str = string;
  export type ts_u8_array = Uint8Array;
  export type ts_i8_array = Int8Array;
  export type ts_u16_array = Uint16Array;
  export type ts_i16_array = Int16Array;
  export type ts_u32_array = Uint32Array;
  export type ts_i32_array = Int32Array;
  export type ts_u64_array = BigUint64Array;
  export type ts_i64_array = BigInt64Array;
  export type ts_f32_array = Float32Array;
  export type ts_f64_array = Float64Array;
  export type ts_str_array = string[];
  export type ts_num_array = number[];
  export type ts_arraybuffer = ArrayBuffer;
  export interface NativeHandle {
    readonly __ferrits_ext?: unique symbol;
  }
  export type ts_ext = NativeHandle;
  export type ts_promise<T> = Promise<T>;

  // Effect / ABI modifiers on return or parameter types (transparent to `tsc`).
  /** Override the exact C linker symbol name for this exported declaration. */
  export type Symbol<Name extends string, Ret> = Ret;
  /** Function may unwind via `ferrits_throw_*` (emits unwind edge & omits `nounwind`). */
  export type Throws<Ret> = Ret;
  /** Function has no observable side effects and always returns (`memory(none) willreturn nounwind`). */
  export type Pure<Ret> = Ret;
  /** Function only reads memory and never mutates observable state (`memory(read) willreturn`). */
  export type Readonly<Ret> = Ret;
  /** Function may invoke TS callbacks / re-enter the runtime (disables `NO_CALLBACKS`). */
  export type Callbacks<Ret> = Ret;
  /** Parameter pointer may be retained past the call (disables `nocapture` escape optimization). */
  export type Captures<T> = T;
  /** Compile-time refusal: any call produces a compile error naming `Reason`. */
  export type Refused<Reason extends string> = never;
}
