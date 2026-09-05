//! The lowerings the API table marks `Custom`: the members whose lowering is
//! control flow rather than a call to a runtime helper.
//!
//! A `Custom` member names its lowering on the line that declares it, so the
//! two cannot drift and neither can be reached without the other. What used to
//! stand here instead was a `match` on the receiver's type in `call.rs`, which
//! every new surface had to be added to by hand and which said nothing about
//! the member it was lowering.

use super::*;

/// What a `Custom` lowering is handed.
///
/// One shape for every member, so the table can name any of them. The member
/// itself comes along because its name is what a surface with more than one
/// `Custom` member dispatches on, and its signature is what the lowering
/// checks its arguments against.
#[derive(Clone)]
pub struct Cx<'a> {
    pub member: &'static crate::api::Member,
    pub call: &'a CallExpression<'a>,
    /// The object the method was called on. A static or a module function has
    /// none, and a lowering that needs one says so rather than assuming.
    pub recv: Option<Operand>,
    pub recv_ty: Ty,
    /// How the receiver is held, which a lowering that answers it needs and
    /// cannot read off its type: `Repr` is a fact about the slot rather than
    /// about the type, and handing a `double` back where an `i64` was wanted
    /// reads the bits as the wrong thing.
    pub recv_repr: Repr,
    pub ty: Ty,
    pub repr: Repr,
    pub span: Span,
    /// How many of the call's arguments this lowering may read, where that is
    /// fewer than were written.
    ///
    /// One lowering serves a member and its callback form: `fs.readdir(p, cb)`
    /// is `fs/promises`'s `readdir(p)` with a reaction on the end, and the
    /// promise lowering has to read its options at the index the promise call
    /// would have written them at rather than find the callback there.
    pub visible: Option<usize>,
}

impl<'a> Cx<'a> {
    pub fn name(&self) -> &'static str {
        self.member.name
    }

    /// The same call with its trailing arguments hidden, for a lowering that
    /// stands in front of another one.
    pub fn upto(&self, n: usize) -> Cx<'a> {
        Cx { visible: Some(n), ..self.clone() }
    }

    /// The receiver, for a lowering that only makes sense with one.
    pub fn receiver(&self, b: &Builder<'a>) -> R<Operand> {
        match &self.recv {
            Some(o) => Ok(o.clone()),
            None => err(b.file, self.span, format!("`{}` needs a receiver", self.member.name)),
        }
    }
}

/// A member whose lowering is control flow rather than a call.
///
/// Higher-ranked over the arena's lifetime, which is why these are free
/// functions and not methods: a method of `impl<'a> Builder<'a>` is bound to
/// one `'a` and cannot be named by a `'static` table.
pub type Lowering = for<'a> fn(&mut Builder<'a>, Cx<'a>) -> R<(RValue, Ty, Repr)>;

/// A property whose value the compiler builds. There is no call to read one
/// from, so it takes the receiver rather than a `Cx`.
///
/// `None` for a module's property, which has none: `module.builtinModules` is
/// a list the compiler holds. A receiver is what `MessageEvent.data` needs,
/// its value being read out of the event under whichever of three tags the
/// box says.
pub type PropLowering = for<'a> fn(
    &mut Builder<'a>,
    Option<(Operand, Ty)>,
    Span,
) -> R<(RValue, Ty, Repr)>;

pub mod array;
pub mod assert;
pub mod atomics;
pub mod async_hooks;
pub mod buffer;
pub mod bytes;
pub mod child;
pub mod collection;
pub mod diagnostics;
pub mod dict;
pub mod reflect;
pub mod regex;
pub mod pg;
pub mod sqlite;
pub mod console;
pub mod crypto;
pub mod date;
pub mod error;
pub mod event;
pub mod ffi;
pub mod fs;
pub mod globals;
pub mod group;
pub mod http;
pub mod http2;
pub mod httpc;
pub mod intl;
pub mod iter;
pub mod json;
pub mod math;
pub mod napi;
pub mod net;
pub mod module;
pub mod number;
pub mod object;
pub mod parallel;
pub mod path;
pub mod process;
pub mod promise;
pub mod querystring;
pub mod readline;
pub mod stats;
pub mod stdio;
pub mod signal;
pub mod stream;
pub mod webevent;
pub mod string;
pub mod subtle;
pub mod text;
pub mod tls;
pub mod url;
pub mod util;
pub mod wasm;
pub mod worker;
pub mod ws;
pub mod zlib;
