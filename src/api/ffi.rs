//! `node:ffi`.
//!
//! The interesting member is `dlopen`, and it is not in this table: what it
//! answers is a record whose field names are the symbols the program wrote and
//! whose field types are the signatures beside them, and neither is something
//! a `'static` table can spell. `infer::call::ffi_dlopen` reads the literal
//! and `build::lower::ffi` emits the opens; the line here is what makes the
//! member exist, carry a signature and be found by name.
//!
//! Everything a call would do at run time is done here instead. Node reaches
//! libffi for every call and measures 15.19 ns against a C `dlsym` loop's
//! 1.28, and all of what that buys is a signature this compiler read while
//! compiling. A signature it cannot read is a compile error naming it, which
//! is what makes the rest safe; there is no cif to fall back to.

use super::*;
use crate::ty::{CType, ForeignSig};
use oxc_ast::ast::{Expression, ObjectPropertyKind};

const RUNTIME: &str = "this reads or writes memory through an address, which a \
                       program here has no pointer type to hold";
const CALLBACK: &str = "a TypeScript closure called from C needs a thunk this \
                        compiler does not emit yet";

members! {
    "ffi" {
        // The one member whose result is a function of what was written at
        // the call. `Todo` is what the table says and the checker never asks:
        // `tc_call` takes this member before the signature is read, because
        // the signature could not describe it.
        opt1 dlopen(Str, Opts) -> _ = Lower::Custom(crate::build::lower::ffi::dlopen);
        fn dlclose(Library) -> Void = Lower::Rt("ts_ffi_close", &[At(0)]);
        // The suffix a shared library has here, which is what a program
        // building a portable path reads.
        prop suffix() -> Str = Lower::Value("ts_ffi_suffix");

        // Declared and not built. Each of the three groups says why.
        fn dlsym(Library, Str) -> BigInt = Lower::Todo;
        fn registerCallback(Str) -> BigInt = Lower::Refused(CALLBACK);
        fn unregisterCallback(BigInt) -> Void = Lower::Refused(CALLBACK);

        // The accessors over a raw address, which a program here cannot hold:
        // what crosses as a `pointer` is a `bigint`, and reading through one
        // is a load this compiler has no type to check.
        fn getInt8(BigInt, Num) -> Num = Lower::Refused(RUNTIME);
        fn getUint8(BigInt, Num) -> Num = Lower::Refused(RUNTIME);
        fn getInt16(BigInt, Num) -> Num = Lower::Refused(RUNTIME);
        fn getUint16(BigInt, Num) -> Num = Lower::Refused(RUNTIME);
        fn getInt32(BigInt, Num) -> Num = Lower::Refused(RUNTIME);
        fn getUint32(BigInt, Num) -> Num = Lower::Refused(RUNTIME);
        fn getInt64(BigInt, Num) -> BigInt = Lower::Refused(RUNTIME);
        fn getUint64(BigInt, Num) -> BigInt = Lower::Refused(RUNTIME);
        fn getFloat32(BigInt, Num) -> Num = Lower::Refused(RUNTIME);
        fn getFloat64(BigInt, Num) -> Num = Lower::Refused(RUNTIME);
        fn setInt8(BigInt, Num, Num) -> Void = Lower::Refused(RUNTIME);
        fn setUint8(BigInt, Num, Num) -> Void = Lower::Refused(RUNTIME);
        fn setInt16(BigInt, Num, Num) -> Void = Lower::Refused(RUNTIME);
        fn setUint16(BigInt, Num, Num) -> Void = Lower::Refused(RUNTIME);
        fn setInt32(BigInt, Num, Num) -> Void = Lower::Refused(RUNTIME);
        fn setUint32(BigInt, Num, Num) -> Void = Lower::Refused(RUNTIME);
        fn setInt64(BigInt, Num, BigInt) -> Void = Lower::Refused(RUNTIME);
        fn setUint64(BigInt, Num, BigInt) -> Void = Lower::Refused(RUNTIME);
        fn setFloat32(BigInt, Num, Num) -> Void = Lower::Refused(RUNTIME);
        fn setFloat64(BigInt, Num, Num) -> Void = Lower::Refused(RUNTIME);

        // Handing this runtime's own memory to C, and taking C's back. Each
        // is an address a program cannot hold, for the reason above.
        fn exportArrayBuffer(ArrayBuffer) -> BigInt = Lower::Refused(RUNTIME);
        fn exportArrayBufferView(Bytes) -> BigInt = Lower::Refused(RUNTIME);
        fn exportString(Str) -> BigInt = Lower::Refused(RUNTIME);
        fn exportBuffer(Buffer) -> BigInt = Lower::Refused(RUNTIME);
        fn toArrayBuffer(BigInt, Num) -> ArrayBuffer = Lower::Refused(RUNTIME);
        fn toBuffer(BigInt, Num) -> Buffer = Lower::Refused(RUNTIME);
        fn getRawPointer(BigInt) -> BigInt = Lower::Refused(RUNTIME);
        opt1 toString(BigInt, Num) -> Str = Lower::Refused(RUNTIME);

        // The loop a C callback would be posted to, which is the callback
        // mechanism once removed.
        fn getCurrentEventLoop() -> BigInt = Lower::Refused(CALLBACK);
    }

    "DynamicLibrary.prototype" {
        fn close() -> Void = Lower::Rt("ts_ffi_close", &[Recv]);
        // The same reading of a literal `dlopen` does, and the same reason it
        // is not a signature here.
        fn getFunctions(Opts) -> _ = Lower::Todo;
        fn getFunction(Str, Opts) -> _ = Lower::Todo;
        fn getSymbol(Str) -> BigInt = Lower::Todo;
        fn getSymbols(Opts) -> _ = Lower::Todo;
        fn functions() -> _ = Lower::Todo;
        fn registerCallback(Str) -> BigInt = Lower::Refused(CALLBACK);
        fn unregisterCallback(BigInt) -> Void = Lower::Refused(CALLBACK);
        fn refCallback(BigInt) -> Void = Lower::Refused(CALLBACK);
        fn unrefCallback(BigInt) -> Void = Lower::Refused(CALLBACK);
    }
}

/// The definitions object a `dlopen` was written with, read once.
///
/// Both halves go through this: the checker turns the answer into the record
/// `functions` is, and the builder emits one `dlsym` per entry. A second
/// reading is how two descriptions of one ABI drift, which is the argument
/// `src/api/mod.rs` opens with.
///
/// `Err` carries the sentence the program gets, and every way of failing here
/// is one: a signature this compiler cannot read is a compile error naming it,
/// because the alternative is a cif built at run time and that is the thing
/// `node:ffi` here exists not to do.
pub fn definitions(e: &Expression<'_>) -> Result<Vec<ForeignSig>, String> {
    let Expression::ObjectExpression(o) = e.without_parentheses() else {
        return Err("`dlopen` takes its definitions written out at the call, as \
                    `{ add: { arguments: [\"i32\", \"i32\"], return: \"i32\" } }`"
            .into());
    };
    let mut out = Vec::with_capacity(o.properties.len());
    for p in &o.properties {
        let ObjectPropertyKind::ObjectProperty(p) = p else {
            return Err("`dlopen`'s definitions take no spread: every symbol has \
                        to be written out, which is what lets the call be one \
                        instruction"
                .into());
        };
        let Some(symbol) = p.key.static_name() else {
            return Err("a symbol in `dlopen`'s definitions has to be written \
                        out; a computed key is a signature this compiler cannot \
                        read"
                .into());
        };
        out.push(signature(symbol.as_ref(), &p.value)?);
    }
    Ok(out)
}

/// One `{ arguments: [...], return: "..." }`, which is what node calls a
/// function signature. Both keys are optional there and default to `[]` and
/// `"void"`.
fn signature(symbol: &str, e: &Expression<'_>) -> Result<ForeignSig, String> {
    let Expression::ObjectExpression(o) = e.without_parentheses() else {
        return Err(format!(
            "`{symbol}`'s signature has to be written out, as \
             `{{ arguments: [\"i32\"], return: \"i32\" }}`"
        ));
    };
    let mut sig =
        ForeignSig { params: Vec::new(), ret: CType::Void, symbol: symbol.to_string() };
    for p in &o.properties {
        let ObjectPropertyKind::ObjectProperty(p) = p else {
            return Err(format!("`{symbol}`'s signature takes no spread"));
        };
        let Some(key) = p.key.static_name() else {
            return Err(format!("`{symbol}`'s signature takes a plain name"));
        };
        match key.as_ref() {
            "return" => sig.ret = ctype(symbol, &p.value)?,
            "arguments" => {
                let Expression::ArrayExpression(a) = p.value.without_parentheses() else {
                    return Err(format!(
                        "`{symbol}`'s `arguments` has to be an array written out at \
                         the call"
                    ));
                };
                for el in &a.elements {
                    let Some(el) = el.as_expression() else {
                        return Err(format!(
                            "`{symbol}`'s `arguments` takes types, not a hole or a \
                             spread"
                        ));
                    };
                    let t = ctype(symbol, el)?;
                    if t == CType::Void {
                        return Err(format!("`{symbol}` has a `void` parameter"));
                    }
                    sig.params.push(t);
                }
            }
            other => {
                return Err(format!(
                    "`{symbol}`'s signature has no `{other}`; it takes `arguments` \
                     and `return`"
                ))
            }
        }
    }
    Ok(sig)
}

fn ctype(symbol: &str, e: &Expression<'_>) -> Result<CType, String> {
    let Expression::StringLiteral(s) = e.without_parentheses() else {
        return Err(format!(
            "a type in `{symbol}`'s signature has to be written out as a string; \
             one computed at run time is a signature this compiler cannot read, \
             and reading it there is what `node:ffi` costs 15.19 nanoseconds a \
             call to do"
        ));
    };
    CType::parse(s.value.as_str()).ok_or_else(|| {
        format!(
            "`{}` is not one of the types `{symbol}`'s signature may name: \
             void, bool, int8, uint8, int16, uint16, int32, uint32, int64, \
             uint64, float32, float64 and pointer, or their short spellings",
            s.value
        )
    })
}
