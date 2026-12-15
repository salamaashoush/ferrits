//! A member's arguments and its options, read the same wherever they are.
//!
//! An options object is a value like any other: written out at the call,
//! held in a variable, taken as a parameter, chosen by a condition or spread
//! from another. Node reads `options.recursive` off whichever arrives, and so
//! does this, by the cheapest way the place it stands in allows.
//!
//! Written out with every name written, each option is read where it stands
//! and no object is made, which is what a call has always lowered to. Held in
//! a value, an option is read from the value's *type* first: a member typed
//! `true` is a constant while compiling whatever variable the object is in,
//! and that is also what `tsc`'s overloads key on. One typed `boolean` or
//! `number` is a load off the layout, and one that may be absent takes the
//! member's default where it is.
//!
//! A string is the exception to the first. The rule beside a member reads
//! `encoding: "utf8"` as the literal it is, and string literal types are
//! erased once checking is over, so what arrives here is a `string`: read as
//! the program runs, having decided all it decides.
//!
//! What a value's type does not name is not read. A slot of one layout may
//! hold a wider one by the prefix rule, and node would read an option off the
//! wider object, so a read of a name the slot's layout lacks and a wider one
//! in its place has is refused rather than answered with the default.

use super::lower::{Args, Passed};
use super::*;

/// The options a member was handed, opened once.
pub(in crate::build) struct Options<'a> {
    from: Source<'a>,
    what: &'static str,
    span: Span,
}

enum Source<'a> {
    Nothing,
    Written(&'a ObjectExpression<'a>),
    /// One option standing where the bag goes, as node lets a few be written:
    /// `readFile(p, "utf8")` is its encoding and `mkdir(p, 0o755)` its mode.
    Lone(&'static str, Passed<'a>),
    /// A value of a layout, which may itself be absent as the program runs.
    Held { value: Operand, ty: Ty },
}

/// A string option as far as compiling can tell.
pub(in crate::build) enum Text {
    Absent,
    Known(String),
    /// Read as the program runs. `always` is false where it may turn out to
    /// be missing, which the operand then says with the null pointer.
    Runs { value: Operand, always: bool },
}

/// One option of a held value: its type, and whether the value or the member
/// may be missing as the program runs.
struct Member {
    ty: Ty,
    maybe: bool,
}

fn bool_like(t: &Ty) -> bool {
    matches!(t, Ty::Bool | Ty::BoolLit(_))
}

fn string_like(t: &Ty) -> bool {
    matches!(t, Ty::Str | Ty::StrLit(_) | Ty::StrSet(_))
}

/// An object literal the lowering can read a property at a time: every one
/// a plain `name: value`. A spread or a computed name makes it a value.
fn written_out<'a>(e: &'a Expression<'a>) -> Option<&'a ObjectExpression<'a>> {
    let Expression::ObjectExpression(o) = e.without_parentheses() else { return None };
    o.properties
        .iter()
        .all(|p| matches!(p, ObjectPropertyKind::ObjectProperty(p)
            if p.key.static_name().is_some() && !p.computed && !p.method && p.kind == PropertyKind::Init))
        .then_some(&**o)
}

fn property<'a>(o: &'a ObjectExpression<'a>, key: &str) -> Option<&'a Expression<'a>> {
    o.properties.iter().find_map(|p| {
        let ObjectPropertyKind::ObjectProperty(p) = p else { return None };
        (p.key.static_name()? == key).then_some(&p.value)
    })
}

/// A value read without running anything: a name, or a member of one.
fn names_a_value(e: &Expression<'_>) -> bool {
    match e.without_parentheses() {
        Expression::Identifier(_) | Expression::ThisExpression(_) => true,
        Expression::StaticMemberExpression(m) => !m.optional && names_a_value(&m.object),
        Expression::TSAsExpression(a) => names_a_value(&a.expression),
        Expression::TSSatisfiesExpression(s) => names_a_value(&s.expression),
        Expression::TSNonNullExpression(n) => names_a_value(&n.expression),
        _ => false,
    }
}

impl<'a> Builder<'a> {
    pub(in crate::build) fn passed_ty(&self, p: &Passed<'a>) -> Ty {
        match p {
            Passed::Written(e) => self.node_ty(e.node_id()),
            Passed::Held(_, ty, _) => ty.clone(),
        }
    }

    /// An argument at its own type.
    pub(in crate::build) fn passed(&mut self, p: &Passed<'a>) -> R<(Operand, Ty, Repr)> {
        match p {
            Passed::Written(e) => {
                let (rv, ty, repr) = self.expr(e)?;
                Ok((self.materialise(rv, ty.clone(), repr), ty, repr))
            }
            Passed::Held(value, ty, repr) => Ok((value.clone(), ty.clone(), *repr)),
        }
    }

    /// An argument as the type a helper takes it at.
    pub(in crate::build) fn passed_as(&mut self, p: &Passed<'a>, want: &Ty, repr: Repr) -> R<Operand> {
        let (rv, ty, r) = match p {
            Passed::Written(e) => self.expr_as(e, want, repr)?,
            Passed::Held(value, ty, r) => self.convert(RValue::Use(value.clone()), ty.clone(), *r, want, repr),
        };
        Ok(self.materialise(rv, ty, r))
    }

    /// The arguments a call wrote, up to the first spread and to `visible`.
    pub(in crate::build) fn written_args(c: &'a CallExpression<'a>, visible: Option<usize>) -> Vec<Passed<'a>> {
        c.arguments
            .iter()
            .take(visible.unwrap_or(usize::MAX))
            .map_while(|a| a.as_expression())
            .map(Passed::Written)
            .collect()
    }

    /// The options at argument `i`, each read from wherever it is.
    pub(in crate::build) fn open(&mut self, cx: &Args<'a>, i: usize) -> R<Options<'a>> {
        self.open_passed(cx.at(i), None, cx.name(), cx.span)
    }

    /// The same where node lets one option stand alone in the bag's place.
    pub(in crate::build) fn open_or(&mut self, cx: &Args<'a>, i: usize, lone: &'static str) -> R<Options<'a>> {
        self.open_passed(cx.at(i), Some(lone), cx.name(), cx.span)
    }

    /// The options an expression is, for a lowering or constructor written
    /// against an AST expression rather than `Args`.
    pub(in crate::build) fn open_expr(
        &mut self,
        arg: Option<&'a Expression<'a>>,
        what: &'static str,
        span: Span,
    ) -> R<Options<'a>> {
        let passed = arg.map(Passed::Written);
        self.open_passed(passed.as_ref(), None, what, span)
    }

    fn open_passed(
        &mut self,
        p: Option<&Passed<'a>>,
        lone: Option<&'static str>,
        what: &'static str,
        span: Span,
    ) -> R<Options<'a>> {
        let nothing = Options { from: Source::Nothing, what, span };
        let Some(p) = p else { return Ok(nothing) };
        if let Passed::Written(e) = p {
            if let Some(o) = written_out(e) {
                return Ok(Options { from: Source::Written(o), what, span });
            }
            match (e.without_parentheses(), lone) {
                (Expression::NullLiteral(_), _) => return Ok(nothing),
                (Expression::StringLiteral(_) | Expression::NumericLiteral(_), Some(key)) => {
                    return Ok(Options { from: Source::Lone(key, p.clone()), what, span });
                }
                _ => {}
            }
        }
        let (value, ty, repr) = self.passed(p)?;
        self.open_value(value, ty, repr, lone, what, span)
    }

    fn open_value(
        &mut self,
        value: Operand,
        ty: Ty,
        repr: Repr,
        lone: Option<&'static str>,
        what: &'static str,
        span: Span,
    ) -> R<Options<'a>> {
        let from = match (ty.inner(), lone) {
            (Ty::Undef | Ty::Null | Ty::Void, _) => Source::Nothing,
            (Ty::Shape(_) | Ty::Iface(_), _) => {
                // A field is read off a local, and a captured variable is a
                // cell holding the object rather than the object.
                let value = match value.place() {
                    Some(Place::Local(_)) => value,
                    _ => self.into_temp(RValue::Use(value), ty.clone(), repr),
                };
                Source::Held { value, ty }
            }
            (held, Some(key)) if string_like(held) || held.is_num() => {
                Source::Lone(key, Passed::Held(value, ty, repr))
            }
            (other, _) => {
                return err(
                    self.file,
                    span,
                    format!(
                        "`{what}` reads its options off an object whose members its type names, and this is a `{}`",
                        self.a.show(other)
                    ),
                )
            }
        };
        Ok(Options { from, what, span })
    }

    /// The options an expression is, for a lowering written against the call
    /// expression: written out, or held in a name, which is read each time an
    /// option is asked for and so has to be something a read changes nothing
    /// about. `shown` is how the member would have them written.
    pub(in crate::build) fn options_of(
        &mut self,
        arg: Option<&'a Expression<'a>>,
        shown: impl FnOnce() -> String,
        span: Span,
    ) -> R<Options<'a>> {
        let what = "this call";
        let Some(e) = arg else { return Ok(Options { from: Source::Nothing, what, span }) };
        if let Expression::ObjectExpression(o) = e.without_parentheses() {
            return Ok(Options { from: Source::Written(o), what, span });
        }
        if names_a_value(e) {
            let (rv, ty, repr) = self.expr(e)?;
            if matches!(ty, Ty::Shape(_) | Ty::Iface(_)) {
                let value = self.materialise(rv, ty.clone(), repr);
                return self.open_value(value, ty, repr, None, what, span);
            }
        }
        err(self.file, span, format!("the options have to be written out at the call here{}", shown()))
    }

    /// The type of one option of a held value, or `None` where its type names
    /// no such member and nothing it may be holding has one either.
    fn held_member(&self, o: &Options<'a>, held: &Ty, key: &str) -> R<Option<Member>> {
        let layout = held.inner();
        if let Some(ty) = self.a.data_member(layout, key) {
            let optional = match layout {
                Ty::Shape(s) | Ty::Iface(s) => self.a.shapes[*s as usize].field(key).is_some_and(|(_, f)| f.optional),
                _ => false,
            };
            if matches!(ty.inner(), Ty::Undef | Ty::Null | Ty::Void) {
                return Ok(None);
            }
            let maybe = held.is_opt() || optional || ty.is_opt();
            return Ok(Some(Member { ty, maybe }));
        }
        match layout {
            Ty::Shape(slot) => {
                let wider = self.a.widened.get(slot).iter().flat_map(|v| v.iter()).copied().find(|w| {
                    *w != *slot && self.a.shapes[*w as usize].field(key).is_some()
                });
                match wider {
                    Some(w) => err(
                        self.file,
                        o.span,
                        format!(
                            "`{}` reads `{key}` off its options, and a `{}` here may be a `{}` held in its \
                             place, whose `{key}` this cannot see; name the wider type where the options are read",
                            o.what,
                            self.a.show(&Ty::Shape(*slot)),
                            self.a.show(&Ty::Shape(w)),
                        ),
                    ),
                    None => Ok(None),
                }
            }
            _ => err(
                self.file,
                o.span,
                format!(
                    "`{}` reads `{key}` off its options, which are held behind `{}` here: whatever is \
                     behind it may carry one this cannot see, so name `{key}` in that type",
                    o.what,
                    self.a.show(layout),
                ),
            ),
        }
    }

    /// The type an option was given, where it is one the member cannot read.
    fn misfit<T>(&self, o: &Options<'a>, key: &str, wanted: &str, got: &Ty) -> R<T> {
        err(
            self.file,
            o.span,
            format!("`{}`'s `{key}` is {wanted}, and the options here give it a `{}`", o.what, self.a.show(got)),
        )
    }

    /// One option as a value of `want`, or `default` where it is not there:
    /// not written, not a member of the value's type, or missing as the
    /// program runs.
    pub(in crate::build) fn option_or(
        &mut self,
        o: &Options<'a>,
        key: &str,
        want: &Ty,
        repr: Repr,
        default: Operand,
    ) -> R<Operand> {
        match &o.from {
            Source::Nothing => Ok(default),
            Source::Written(obj) => match property(obj, key) {
                None => Ok(default),
                Some(e) => self.passed_or(&Passed::Written(e), want, repr, default),
            },
            Source::Lone(lone, p) if *lone == key => {
                let p = p.clone();
                self.passed_or(&p, want, repr, default)
            }
            Source::Lone(..) => Ok(default),
            Source::Held { value, ty } => {
                let (value, ty) = (value.clone(), ty.clone());
                let Some(member) = self.held_member(o, &ty, key)? else { return Ok(default) };
                if !self.fits(member.ty.inner(), want) {
                    return self.misfit(o, key, &format!("a `{}`", self.a.show(want)), &member.ty);
                }
                if !member.maybe {
                    let (rv, got, r) = self.member_value(value, &ty, key, &member.ty)?;
                    let (rv, got, r) = self.convert(rv, got, r, want, repr);
                    return Ok(self.materialise(rv, got, r));
                }
                let out = self.temp(want.clone(), repr);
                let (missing, join) = (self.fresh(), self.fresh());
                let mut here = value.clone();
                if ty.is_opt() {
                    let absent = self.is_nullish(value.clone(), &ty);
                    let present = self.fresh();
                    self.terminate(Term::If { cond: absent, then: missing, else_: present });
                    self.start(present);
                    let (rv, got, r) = self.convert(RValue::Use(value), ty.clone(), Repr::F64, ty.inner(), Repr::F64);
                    here = self.into_temp(rv, got, r);
                }
                let (rv, got, r) = self.member_value(here, ty.inner(), key, &member.ty)?;
                let read = self.into_temp(rv, got.clone(), r);
                self.assign_present(out, (read, &got, r), (want, repr), missing);
                self.terminate(Term::Goto(join));
                self.start(missing);
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(default)));
                self.terminate(Term::Goto(join));
                self.start(join);
                Ok(Operand::Copy(Place::Local(out)))
            }
        }
    }

    /// Whether a member of this type can be read as `want`.
    fn fits(&self, held: &Ty, want: &Ty) -> bool {
        match want.inner() {
            Ty::Bool => bool_like(held),
            Ty::Num => held.is_num(),
            Ty::Str => string_like(held),
            Ty::Unknown | Ty::Any => true,
            other => held.widen_lits().assignable_to(other),
        }
    }

    /// Stores `read` into `out` as `want`, branching to `missing` first where
    /// its type lets it be absent and `want` has no way to say so.
    fn assign_present(&mut self, out: LocalId, read: (Operand, &Ty, Repr), want: (&Ty, Repr), missing: BlockId) {
        let ((read, got, r), (want, repr)) = (read, want);
        if got.is_opt() && !want.is_opt() {
            let absent = self.is_nullish(read.clone(), got);
            let present = self.fresh();
            self.terminate(Term::If { cond: absent, then: missing, else_: present });
            self.start(present);
        }
        let (rv, _, _) = self.convert(RValue::Use(read), got.clone(), r, want, repr);
        self.emit(StmtKind::Assign(Place::Local(out), rv));
    }

    /// An argument or a written option as `want`, or `default` where its
    /// type lets it be absent and it is.
    fn passed_or(&mut self, p: &Passed<'a>, want: &Ty, repr: Repr, default: Operand) -> R<Operand> {
        let ty = self.passed_ty(p);
        if matches!(ty.inner(), Ty::Undef | Ty::Null | Ty::Void) {
            self.passed(p)?;
            return Ok(default);
        }
        if !ty.is_opt() || want.is_opt() {
            return self.passed_as(p, want, repr);
        }
        let (read, got, r) = self.passed(p)?;
        let out = self.temp(want.clone(), repr);
        let (missing, join) = (self.fresh(), self.fresh());
        self.assign_present(out, (read, &got, r), (want, repr), missing);
        self.terminate(Term::Goto(join));
        self.start(missing);
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(default)));
        self.terminate(Term::Goto(join));
        self.start(join);
        Ok(Operand::Copy(Place::Local(out)))
    }

    /// A boolean option as a value, `default` where it is not there. A
    /// literal written out and a member typed as one are constants.
    pub(in crate::build) fn flag_or(&mut self, o: &Options<'a>, key: &str, default: bool) -> R<Operand> {
        if let Some(known) = self.flag_constant(o, key)? {
            return Ok(Operand::Const(Const::Bool(known.unwrap_or(default))));
        }
        self.option_or(o, key, &Ty::Bool, Repr::Int, Operand::Const(Const::Bool(default)))
    }

    /// What compiling alone says of a boolean option: `Some(None)` for not
    /// there, `Some(Some(b))` for a constant, `None` for one the run decides.
    fn flag_constant(&mut self, o: &Options<'a>, key: &str) -> R<Option<Option<bool>>> {
        match &o.from {
            Source::Nothing | Source::Lone(..) => Ok(Some(None)),
            Source::Written(obj) => match property(obj, key).map(Expression::without_parentheses) {
                None => Ok(Some(None)),
                Some(Expression::BooleanLiteral(b)) => Ok(Some(Some(b.value))),
                Some(e) => match self.node_ty(e.node_id()) {
                    Ty::Bool | Ty::BoolLit(_) | Ty::Undef | Ty::Null | Ty::Void => Ok(None),
                    t if t.is_opt() && bool_like(t.inner()) => Ok(None),
                    other => self.misfit(o, key, "a boolean", &other),
                },
            },
            Source::Held { ty, .. } => {
                let ty = ty.clone();
                match self.held_member(o, &ty, key)? {
                    None => Ok(Some(None)),
                    Some(Member { ty: Ty::BoolLit(b), maybe: false }) => Ok(Some(Some(b))),
                    Some(member) if bool_like(member.ty.inner()) => Ok(None),
                    Some(member) => self.misfit(o, key, "a boolean", &member.ty),
                }
            }
        }
    }

    /// A boolean option that picks between behaviours the compiler emits and
    /// so has to be known here: written `true` or `false`, or typed as one.
    pub(in crate::build) fn flag_known(&mut self, o: &Options<'a>, key: &str) -> R<Option<bool>> {
        if let Source::Written(obj) = &o.from {
            return match property(obj, key).map(Expression::without_parentheses) {
                None => Ok(None),
                Some(Expression::BooleanLiteral(b)) => Ok(Some(b.value)),
                Some(_) => err(self.file, o.span, format!("`{key}` has to be written as `true` or `false` here")),
            };
        }
        if let Some(known) = self.flag_constant(o, key)? {
            return Ok(known);
        }
        err(
            self.file,
            o.span,
            format!(
                "`{key}` decides what `{}` is while compiling, so the options here have to type it `true` or \
                 `false` rather than `boolean`, or leave it out",
                o.what
            ),
        )
    }

    /// A string option. A literal written out is known while compiling; any
    /// other is read as the program runs, a member typed as one string among
    /// them, that type being `string` by now.
    pub(in crate::build) fn text(&mut self, o: &Options<'a>, key: &str) -> R<Text> {
        let (ty, maybe) = match &o.from {
            Source::Nothing => return Ok(Text::Absent),
            Source::Written(obj) => match property(obj, key) {
                None => return Ok(Text::Absent),
                Some(e) => match e.without_parentheses() {
                    Expression::StringLiteral(s) => return Ok(Text::Known(s.value.to_string())),
                    Expression::NullLiteral(_) => return Ok(Text::Absent),
                    _ => {
                        let ty = self.node_ty(e.node_id());
                        let maybe = ty.is_opt();
                        (ty, maybe)
                    }
                },
            },
            Source::Lone(lone, p) if *lone == key => match p {
                Passed::Written(e) => match e.without_parentheses() {
                    Expression::StringLiteral(s) => return Ok(Text::Known(s.value.to_string())),
                    _ => return Ok(Text::Absent),
                },
                Passed::Held(_, ty, _) => (ty.clone(), ty.is_opt()),
            },
            Source::Lone(..) => return Ok(Text::Absent),
            Source::Held { ty, .. } => {
                let ty = ty.clone();
                match self.held_member(o, &ty, key)? {
                    None => return Ok(Text::Absent),
                    Some(member) => (member.ty, member.maybe),
                }
            }
        };
        match ty.inner() {
            Ty::Undef | Ty::Null | Ty::Void => return Ok(Text::Absent),
            held if string_like(held) => {}
            _ => return self.misfit(o, key, "a string", &ty),
        }
        let want = if maybe { Ty::Str.opt() } else { Ty::Str };
        let value = self.option_or(o, key, &want, Repr::F64, Operand::Const(Const::Undef))?;
        Ok(Text::Runs { value, always: !maybe })
    }

    /// A string option that picks between behaviours the compiler emits.
    pub(in crate::build) fn text_known(&mut self, o: &Options<'a>, key: &str) -> R<Option<String>> {
        if let Source::Written(obj) = &o.from
            && let Some(e) = property(obj, key)
            && !matches!(e, Expression::StringLiteral(_))
        {
            return err(self.file, o.span, format!("`{key}` has to be written out as a string here"));
        }
        match self.text(o, key)? {
            Text::Absent => Ok(None),
            Text::Known(s) => Ok(Some(s)),
            Text::Runs { .. } => err(
                self.file,
                o.span,
                format!(
                    "`{key}` picks what `{}` is while compiling, and a string held in a value is known only \
                     as the program runs; write the options out at the call",
                    o.what
                ),
            ),
        }
    }

    /// One option as `want`, or as its own type where none is asked for, and
    /// `None` where it is not there. One that may be missing as the program
    /// runs is the null pointer where the type it is read at can say so, and
    /// is otherwise refused: the caller's default is decided while compiling.
    pub(in crate::build) fn option_value(
        &mut self,
        o: &Options<'a>,
        key: &str,
        want: Option<(&Ty, Repr)>,
    ) -> R<Option<Operand>> {
        match &o.from {
            Source::Nothing | Source::Lone(..) => Ok(None),
            Source::Written(obj) => {
                let Some(e) = property(obj, key) else { return Ok(None) };
                let (rv, t, r) = match want {
                    Some((want, repr)) => self.expr_as(e, want, repr)?,
                    None => self.expr(e)?,
                };
                Ok(Some(self.materialise(rv, t, r)))
            }
            Source::Held { value, ty } => {
                let (value, ty) = (value.clone(), ty.clone());
                let Some(member) = self.held_member(o, &ty, key)? else { return Ok(None) };
                if member.maybe {
                    let absent = Operand::Const(Const::Undef);
                    let own = member.ty.inner().clone();
                    match want {
                        Some((want, repr)) if want.is_opt() || matches!(want, Ty::Unknown | Ty::Any) => {
                            return self.option_or(o, key, want, repr, absent).map(Some);
                        }
                        None if own.is_ptr() => {
                            return self.option_or(o, key, &own.opt(), Repr::F64, absent).map(Some);
                        }
                        _ => {}
                    }
                    return err(
                        self.file,
                        o.span,
                        format!(
                            "`{key}` may be missing from the options held here, and what `{}` does without it \
                             is decided while compiling; write the options out at the call",
                            o.what
                        ),
                    );
                }
                let (rv, got, r) = self.member_value(value, &ty, key, &member.ty)?;
                let (rv, got, r) = match want {
                    Some((want, repr)) => {
                        if !self.fits(member.ty.inner(), want) {
                            return self.misfit(o, key, &format!("a `{}`", self.a.show(want)), &member.ty);
                        }
                        self.convert(rv, got, r, want, repr)
                    }
                    None => (rv, got, r),
                };
                Ok(Some(self.materialise(rv, got, r)))
            }
        }
    }

    /// Every name the options carry that the member does not take: a key
    /// written at the call, or a member of the type of a value.
    pub(in crate::build) fn option_keys(&self, o: &Options<'a>) -> Vec<String> {
        match &o.from {
            Source::Nothing | Source::Lone(..) => Vec::new(),
            Source::Written(obj) => obj
                .properties
                .iter()
                .filter_map(|p| match p {
                    ObjectPropertyKind::ObjectProperty(p) => p.key.static_name().map(|n| n.to_string()),
                    ObjectPropertyKind::SpreadProperty(_) => None,
                })
                .collect(),
            Source::Held { ty, .. } => match ty.inner() {
                Ty::Shape(s) | Ty::Iface(s) => {
                    self.a.shapes[*s as usize].fields.iter().map(|f| f.name.clone()).collect()
                }
                _ => Vec::new(),
            },
        }
    }

    /// Whether the options were written out at the call.
    pub(in crate::build) fn options_written(&self, o: &Options<'a>) -> Option<&'a ObjectExpression<'a>> {
        match &o.from {
            Source::Written(obj) => Some(obj),
            _ => None,
        }
    }

    /// Whether an option is among them as far as compiling can tell: written
    /// at the call, or a member of the type of the value they are held in.
    pub(in crate::build) fn option_named(&self, o: &Options<'a>, key: &str) -> R<bool> {
        match &o.from {
            Source::Nothing => Ok(false),
            Source::Written(obj) => Ok(property(obj, key).is_some()),
            Source::Lone(lone, _) => Ok(*lone == key),
            Source::Held { ty, .. } => Ok(self.held_member(o, ty, key)?.is_some()),
        }
    }

    /// Refuses a name among the options that the member does not take.
    pub(in crate::build) fn options_only(&self, o: &Options<'a>, allowed: &[&str], what: &str) -> R<()> {
        match self.option_keys(o).into_iter().find(|name| !allowed.contains(&name.as_str())) {
            Some(name) => err(
                self.file,
                o.span,
                format!("`{what}` has no `{name}` option; it takes {}", allowed.join(" and ")),
            ),
            None => Ok(()),
        }
    }
}

impl Options<'_> {
    pub(in crate::build) fn span(&self) -> Span {
        self.span
    }
}
