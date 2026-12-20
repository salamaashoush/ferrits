// Module form of `ferrits:native` loaded by `ferrits`'s module graph when native
// `.d.ts` files write `import type { i32, f32, i53, cstr, ... } from "ferrits:native"`.

export type i8 = number;
export type u8 = number;
export type i16 = number;
export type u16 = number;
export type i32 = number;
export type u32 = number;
export type i53 = number;
export type i64 = bigint;
export type u64 = bigint;
export type isize = bigint;
export type usize = bigint;
export type f32 = number;
export type f64 = number;
export type bool = boolean;
export type raw_ptr = bigint | null;

export type cstr = string;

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

export type Symbol<Name extends string, Ret> = Ret;
export type Throws<Ret> = Ret;
export type Pure<Ret> = Ret;
export type Readonly<Ret> = Ret;
export type Callbacks<Ret> = Ret;
export type Captures<T> = T;
export type Refused<Reason extends string> = never;
