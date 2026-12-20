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

const CALLBACK: &str = "the loop a C callback would be posted to, which a \
                        callback here does not need: a thunk runs the closure on \
                        the thread that called it, which is node's own rule too";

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
        fn dlsym(Library, Str) -> BigInt =
            Lower::Custom(crate::build::lower::ffi::dlsym);
        // Reading and writing through an address. The member's own name says
        // which width and which sign, so the helper is settled here rather
        // than by anything at run time, and the two 64-bit ones cross as a
        // `bigint` for the reason every other `int64` does.
        fn getInt8(BigInt, Num) -> Num =
            Lower::Custom(crate::build::lower::ffi::peek);
        fn getUint8(BigInt, Num) -> Num =
            Lower::Custom(crate::build::lower::ffi::peek);
        fn getInt16(BigInt, Num) -> Num =
            Lower::Custom(crate::build::lower::ffi::peek);
        fn getUint16(BigInt, Num) -> Num =
            Lower::Custom(crate::build::lower::ffi::peek);
        fn getInt32(BigInt, Num) -> Num =
            Lower::Custom(crate::build::lower::ffi::peek);
        fn getUint32(BigInt, Num) -> Num =
            Lower::Custom(crate::build::lower::ffi::peek);
        fn getInt64(BigInt, Num) -> BigInt =
            Lower::Custom(crate::build::lower::ffi::peek);
        fn getUint64(BigInt, Num) -> BigInt =
            Lower::Custom(crate::build::lower::ffi::peek);
        fn getFloat32(BigInt, Num) -> Num =
            Lower::Custom(crate::build::lower::ffi::peek);
        fn getFloat64(BigInt, Num) -> Num =
            Lower::Custom(crate::build::lower::ffi::peek);
        fn setInt8(BigInt, Num, Num) -> Void =
            Lower::Custom(crate::build::lower::ffi::poke);
        fn setUint8(BigInt, Num, Num) -> Void =
            Lower::Custom(crate::build::lower::ffi::poke);
        fn setInt16(BigInt, Num, Num) -> Void =
            Lower::Custom(crate::build::lower::ffi::poke);
        fn setUint16(BigInt, Num, Num) -> Void =
            Lower::Custom(crate::build::lower::ffi::poke);
        fn setInt32(BigInt, Num, Num) -> Void =
            Lower::Custom(crate::build::lower::ffi::poke);
        fn setUint32(BigInt, Num, Num) -> Void =
            Lower::Custom(crate::build::lower::ffi::poke);
        fn setInt64(BigInt, Num, BigInt) -> Void =
            Lower::Custom(crate::build::lower::ffi::poke);
        fn setUint64(BigInt, Num, BigInt) -> Void =
            Lower::Custom(crate::build::lower::ffi::poke);
        fn setFloat32(BigInt, Num, Num) -> Void =
            Lower::Custom(crate::build::lower::ffi::poke);
        fn setFloat64(BigInt, Num, Num) -> Void =
            Lower::Custom(crate::build::lower::ffi::poke);

        // This runtime's bytes into memory C owns. The caller supplies the
        // address and the room, which is node's own shape and the only one
        // that can be safe: nothing here may hand out the address of its own
        // memory, the allocator being free to move or free it.
        fn exportArrayBuffer(ArrayBuffer, BigInt, Num) -> Void =
            Lower::Custom(crate::build::lower::ffi::export_bytes);
        fn exportArrayBufferView(Bytes, BigInt, Num) -> Void =
            Lower::Custom(crate::build::lower::ffi::export_bytes);
        fn exportBuffer(Buffer, BigInt, Num) -> Void =
            Lower::Custom(crate::build::lower::ffi::export_bytes);
        opt3 exportString(Str, BigInt, Num, BufEnc) -> Void =
            Lower::Custom(crate::build::lower::ffi::export_string);
        // And C's back as this runtime's, by copy. A view over C's memory
        // would be a payload the allocator never issued.
        fn toArrayBuffer(BigInt, Num) -> ArrayBuffer =
            Lower::Custom(crate::build::lower::ffi::to_bytes);
        fn toBuffer(BigInt, Num) -> Buffer =
            Lower::Custom(crate::build::lower::ffi::to_bytes);
        // The address alone: node reads to the terminator and answers `null`
        // for a null pointer rather than throwing.
        fn toString(BigInt) -> (Null<Str>) =
            Lower::Custom(crate::build::lower::ffi::to_string);
        // The address of a function this compiler resolved, which is what
        // node's `WrappedFunction.pointer` is.
        fn getRawPointer((Fn() -> Void)) -> BigInt = Lower::Refused(
            "a foreign function is an address here rather than an object with a \
             property, so `getSymbol` is what answers one",
        );

        // The loop a C callback would be posted to, which is the callback
        // mechanism once removed.
        fn getCurrentEventLoop() -> BigInt = Lower::Refused(CALLBACK);
    }

    "ffi.types" {
        prop VOID() -> Str = Lower::Const(S("void"));
        prop POINTER() -> Str = Lower::Const(S("pointer"));
        prop BUFFER() -> Str = Lower::Const(S("buffer"));
        prop ARRAY_BUFFER() -> Str = Lower::Const(S("arraybuffer"));
        prop FUNCTION() -> Str = Lower::Const(S("function"));
        prop BOOL() -> Str = Lower::Const(S("bool"));
        prop CHAR() -> Str = Lower::Const(S("char"));
        prop STRING() -> Str = Lower::Const(S("string"));
        prop FLOAT() -> Str = Lower::Const(S("float"));
        prop DOUBLE() -> Str = Lower::Const(S("double"));
        prop INT_8() -> Str = Lower::Const(S("int8"));
        prop UINT_8() -> Str = Lower::Const(S("uint8"));
        prop INT_16() -> Str = Lower::Const(S("int16"));
        prop UINT_16() -> Str = Lower::Const(S("uint16"));
        prop INT_32() -> Str = Lower::Const(S("int32"));
        prop UINT_32() -> Str = Lower::Const(S("uint32"));
        prop INT_64() -> Str = Lower::Const(S("int64"));
        prop UINT_64() -> Str = Lower::Const(S("uint64"));
        prop FLOAT_32() -> Str = Lower::Const(S("float32"));
        prop FLOAT_64() -> Str = Lower::Const(S("float64"));
    }

    "DynamicLibrary.prototype" {
        fn close() -> Void = Lower::Rt("ts_ffi_close", &[Recv]);
        // The same reading of a literal `dlopen` does, and the same reason it
        // is not a signature here.
        // The same reading of a literal `dlopen` does. `tc_ffi_functions` is
        // the other half; neither is a signature here, the field names being
        // the program's own.
        fn getFunctions(Opts) -> _ =
            Lower::Custom(crate::build::lower::ffi::get_functions);
        fn getFunction(Str, Opts) -> _ =
            Lower::Custom(crate::build::lower::ffi::get_function);
        fn getSymbol(Str) -> BigInt =
            Lower::Custom(crate::build::lower::ffi::get_symbol);
        // Node's own two that answer every symbol already resolved, which is a
        // question about a handle's state rather than about the program: this
        // compiler resolves them where they are named and keeps no table to
        // enumerate.
        fn getSymbols() -> _ = Lower::Refused(
            "every symbol here is resolved where the program names it, so there is \
             no table of them to answer with",
        );
        prop functions() -> _ = Lower::Refused(
            "every symbol here is resolved where the program names it, so there is \
             no table of them to answer with",
        );
        // A TypeScript closure C can call, whose signature is read at the
        // call the way `dlopen`'s definitions are: `tc_ffi_callback` is the
        // other half, the parameter types being the C ones and so unspellable
        // here.
        opt1 registerCallback((Fn() -> Void), Opts) -> BigInt =
            Lower::Custom(crate::build::lower::ffi::register_callback);
        fn unregisterCallback(BigInt) -> Void =
            Lower::Custom(crate::build::lower::ffi::unregister_callback);
        // Node keeps a callback alive against its garbage collector. There is
        // none here: the registration holds a reference until it is
        // unregistered, which is what these two ask for and get by default.
        fn refCallback(BigInt) -> Void = Lower::Refused(
            "a registration holds its closure until `unregisterCallback`, there \
             being no collector here to keep it from",
        );
        fn unrefCallback(BigInt) -> Void = Lower::Refused(
            "a registration holds its closure until `unregisterCallback`, there \
             being no collector here to keep it from",
        );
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

/// One signature under a symbol the caller names, for `getFunction`, whose
/// two halves arrive at different arguments.
pub fn one_signature(symbol: &str, e: &Expression<'_>) -> Result<ForeignSig, String> {
    signature(symbol, e)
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

/// Which argument of a `registerCallback` is the function and which is the
/// signature.
///
/// Node's runtime takes them in either order and its declarations only spell
/// one, so a program that satisfies `tsc` writes the signature first and a
/// program that reads node's own examples writes it second. Both run there, so
/// both run here, and which is which is decided by what was written rather
/// than by position.
pub fn callback_parts<'a>(
    c: &'a oxc_ast::ast::CallExpression<'a>,
) -> Option<(&'a Expression<'a>, Option<&'a Expression<'a>>)> {
    let is_fn = |e: &Expression<'_>| {
        matches!(
            e.without_parentheses(),
            Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_)
        )
    };
    let first = c.arguments.first().and_then(|a| a.as_expression())?;
    let Some(second) = c.arguments.get(1).and_then(|a| a.as_expression()) else {
        // One argument, which node reads as the function under a `void ()`
        // signature.
        return is_fn(first).then_some((first, None));
    };
    if is_fn(first) {
        Some((first, Some(second)))
    } else if is_fn(second) {
        Some((second, Some(first)))
    } else {
        None
    }
}
