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

/// One argument a member was handed: the expression a call wrote, which is
/// evaluated where the lowering asks for it, or a value that already is one.
#[derive(Clone)]
pub enum Passed<'a> {
    Written(&'a Expression<'a>),
    Held(Operand, Ty, Repr),
}

/// What an `Args` lowering is handed, which is `Cx` without the call.
///
/// A member is called where a program writes the call, and also where it was
/// read as a value and called later, and where a module stands behind an
/// interface and one of its functions is the method. Only the first has a
/// call expression, so a lowering that is to serve all three reads its
/// arguments here and through `build/options.rs`.
#[derive(Clone)]
pub struct Args<'a> {
    pub member: &'static crate::api::Member,
    pub passed: Vec<Passed<'a>>,
    pub recv: Option<Operand>,
    pub recv_ty: Ty,
    pub ty: Ty,
    pub repr: Repr,
    pub span: Span,
}

impl<'a> Args<'a> {
    /// The member's arguments as values, for a body with no call behind it.
    pub fn held(member: &'static crate::api::Member, values: &[(Operand, Ty, Repr)], ty: Ty, span: Span) -> Self {
        Args {
            member,
            passed: values.iter().map(|(value, ty, repr)| Passed::Held(value.clone(), ty.clone(), *repr)).collect(),
            recv: None,
            recv_ty: Ty::Void,
            ty,
            repr: Repr::F64,
            span,
        }
    }

    pub fn name(&self) -> &'static str {
        self.member.name
    }

    pub fn at(&self, i: usize) -> Option<&Passed<'a>> {
        self.passed.get(i)
    }

    pub fn receiver(&self, b: &Builder<'a>) -> R<Operand> {
        match &self.recv {
            Some(o) => Ok(o.clone()),
            None => err(b.file, self.span, format!("`{}` needs a receiver", self.member.name)),
        }
    }
}

pub type ArgsLowering = for<'a> fn(&mut Builder<'a>, Args<'a>) -> R<(RValue, Ty, Repr)>;

pub type ValueLowering = for<'a> fn(
    &mut Builder<'a>, &[(Operand, Ty, Repr)], Span,
) -> R<(RValue, Ty, Repr)>;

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

// Every lowering file under this directory, written by `build.rs` from the
// listing.
include!(concat!(env!("OUT_DIR"), "/lower_registry.rs"));
