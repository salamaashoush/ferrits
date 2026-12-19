//! A class's statics, read, written and called through the class.
//!
//! A static is resolved while compiling wherever the class is known: written
//! by name, or arriving as a value no class below declares the member again
//! under. Only where a class below does is the value asked which class it
//! is, by the entry its constructor carries, and that is a compare a class
//! rather than a lookup by name.

use std::sync::Arc;
use super::*;
use crate::infer::{StaticArm, StaticTarget};

/// The class a static is reached through.
#[derive(Clone)]
pub(in crate::build) enum Statics {
    /// Written by name: that class and no other, its value made only where
    /// something needs it.
    Named(String),
    /// A value typed as this class's constructor, which may be any class
    /// below it.
    Value(Operand, String),
}

impl Statics {
    pub(in crate::build) fn class(&self) -> &str {
        match self {
            Statics::Named(class) | Statics::Value(_, class) => class,
        }
    }

    fn exact(&self) -> bool {
        matches!(self, Statics::Named(_))
    }
}

impl<'a> Builder<'a> {
    /// The class whose statics a member of this object names, and whether
    /// the object is that class written out.
    pub(in crate::build) fn statics_class(&self, object: &Expression<'_>) -> Option<(String, bool)> {
        if let Some(class) = self.class_value(object) {
            return Some((class, true));
        }
        match self.node_ty_opt(object.node_id())?.inner() {
            Ty::Fn(sig) => crate::infer::class_constructed(sig).map(|class| (class, false)),
            _ => None,
        }
    }

    /// The same, with a class that arrives as a value evaluated.
    pub(in crate::build) fn statics_of(&mut self, object: &'a Expression<'a>) -> R<Option<Statics>> {
        let Some((class, exact)) = self.statics_class(object) else { return Ok(None) };
        if exact {
            return Ok(Some(Statics::Named(class)));
        }
        let (rv, ty, repr) = self.expr(object)?;
        let value = self.materialise(rv, ty, repr);
        Ok(Some(Statics::Value(value, class)))
    }

    /// The class a `#private` static is reached through, or nothing where
    /// the object is no class with one.
    ///
    /// A class below the one that declares a private static has none: node
    /// throws where a body reads `this.#n` with such a class as `this`, so a
    /// value that may be one is refused rather than answered from the base.
    pub(in crate::build) fn private_statics_of(&mut self, object: &'a Expression<'a>, name: &str, span: Span) -> R<Option<Statics>> {
        let Some((class, exact)) = self.statics_class(object) else { return Ok(None) };
        if exact {
            return Ok(Some(Statics::Named(class)));
        }
        if self.a.static_member(&class, name).is_none() {
            return Ok(None);
        }
        if let Some(below) = self.a.class_values(&class).into_iter().find(|k| *k != class) {
            return err(
                self.file,
                span,
                format!(
                    "`{name}` is private to `{class}`, and this value may be `{below}`, which has none \
                     and throws in node where it is read: name the class, `{class}.{name}`"
                ),
            );
        }
        self.statics_of(object)
    }

    /// The class as a constructor value.
    fn statics_value(&mut self, of: &Statics, span: Span) -> R<Operand> {
        match of {
            Statics::Value(value, _) => Ok(value.clone()),
            Statics::Named(class) => {
                let (rv, ty, repr) = self.constructor_value(class, span)?;
                Ok(self.into_temp(rv, ty, repr))
            }
        }
    }

    /// The class as the `this` one static takes, which is the constructor
    /// of the class that declared the static: a class below it with a
    /// constructor of its own is called through the declaring class's
    /// parameters, as it is wherever a `typeof Base` holds it.
    pub(in crate::build) fn static_this(&mut self, of: &Statics, sig: &FnSig, span: Span) -> R<Option<Operand>> {
        let Some(want) = &sig.receiver else { return Ok(None) };
        let value = self.statics_value(of, span)?;
        let held = match value.local() {
            Some(local) => self.body.ty_of(local).clone(),
            None => Ty::Fn(Arc::new(self.a.classes[of.class()].constructor_type())),
        };
        let (rv, ty, repr) = self.convert(RValue::Use(value), held, Repr::F64, want, Repr::F64);
        Ok(Some(self.materialise(rv, ty, repr)))
    }

    /// The constructor `hops` bases above the class a value is, under
    /// whatever adapter it arrived in: the one whose environment holds what
    /// that class keeps.
    fn class_home(&mut self, of: &Statics, from: &str, hops: u32, span: Span) -> R<Operand> {
        let value = self.statics_value(of, span)?;
        let mut current = match of {
            Statics::Named(_) => value,
            Statics::Value(..) => {
                let ty = Ty::Fn(Arc::new(self.a.classes[from].constructor_type()));
                let entry = self.constructor_entry_of(from);
                let raw = self.rt_call(
                    "ts_class_find_home",
                    vec![value.clone(), Operand::Const(Const::FnRef(entry))],
                    Ty::Undef,
                    Repr::F64,
                );
                let raw = self.into_temp(raw, Ty::Undef, Repr::F64);
                if let Some(local) = raw.local() {
                    self.body.locals[local as usize].borrows = value.local();
                }
                self.into_temp(RValue::Use(raw), ty, Repr::F64)
            }
        };
        let mut class = from.to_string();
        for _ in 0..hops {
            let Some(base) = self.a.classes[&class].base.clone() else {
                return err(self.file, span, format!("`{class}` has no base constructor to read a static through"));
            };
            let ty = Ty::Fn(Arc::new(self.a.classes[&base].constructor_type()));
            current = self.borrowed_constructor("ts_class_base", current, ty);
            class = base;
        }
        Ok(current)
    }

    /// A constructor a helper answers out of another without taking a
    /// reference, held as a value of its own.
    fn borrowed_constructor(&mut self, helper: &'static str, of: Operand, ty: Ty) -> Operand {
        let raw = self.rt_call(helper, vec![of.clone()], Ty::Undef, Repr::F64);
        let raw = self.into_temp(raw, Ty::Undef, Repr::F64);
        if let Some(local) = raw.local() {
            self.body.locals[local as usize].borrows = of.local();
        }
        self.into_temp(RValue::Use(raw), ty, Repr::F64)
    }

    /// The environment of a class's own constructor value, and its layout.
    fn class_slots(&mut self, home: &Operand, owner: &str, span: Span) -> R<(LocalId, u32)> {
        let (Some(home), Some(shape)) = (home.local(), self.class_environment(owner)) else {
            return err(self.file, span, format!("`{owner}` keeps no statics on its constructor"));
        };
        let env = self.into_temp(
            RValue::Load(Place::Field { base: home, index: 1, owner: FieldOwner::Closure }),
            Ty::Undef,
            Repr::F64,
        );
        let env = env.local().expect("a loaded environment is a local");
        self.body.locals[env as usize].borrows = Some(home);
        Ok((env, shape))
    }

    /// Where one arm's field is kept, or nothing where the arm is an
    /// accessor or a method.
    fn static_arm_place(&mut self, of: &Statics, arm: &StaticArm, span: Span) -> R<Option<(Place, Ty, Repr)>> {
        match &arm.target {
            StaticTarget::Global { owner, field } => {
                let global = Analysis::static_global(owner, &field.name);
                Ok(Some((Place::Global(global), field.ty.clone(), field.repr)))
            }
            StaticTarget::Slot { owner, field, hops, slot } => {
                let home = self.class_home(of, &arm.classes[0], *hops, span)?;
                let (env, shape) = self.class_slots(&home, owner, span)?;
                let place = Place::Field { base: env, index: *slot, owner: FieldOwner::Env(shape) };
                Ok(Some((place, field.ty.clone(), field.repr)))
            }
            _ => Ok(None),
        }
    }

    /// Run `each` in the arm the value's class falls in.
    ///
    /// The arm naming the most classes is what is left once the others have
    /// said no, so a static one class declares again costs one compare.
    pub(in crate::build) fn class_arms<T>(
        &mut self,
        value: &Operand,
        arms: &[(Vec<String>, T)],
        mut each: impl FnMut(&mut Self, &T) -> R<()>,
    ) -> R<()> {
        let mut last = 0;
        for (i, (classes, _)) in arms.iter().enumerate() {
            if classes.len() > arms[last].0.len() {
                last = i;
            }
        }
        let join = self.fresh();
        for (i, (classes, arm)) in arms.iter().enumerate() {
            if i == last {
                continue;
            }
            let hit = self.fresh();
            for class in classes {
                let entry = self.constructor_entry_of(class);
                let is = self.rt_call(
                    "ts_class_is",
                    vec![value.clone(), Operand::Const(Const::FnRef(entry))],
                    Ty::Bool,
                    Repr::Int,
                );
                let is = self.into_temp(is, Ty::Bool, Repr::Int);
                let next = self.fresh();
                self.terminate(Term::If { cond: is, then: hit, else_: next });
                self.start(next);
            }
            let rest = self.fresh();
            self.terminate(Term::Goto(rest));
            self.start(hit);
            each(self, arm)?;
            self.terminate(Term::Goto(join));
            self.start(rest);
        }
        each(self, &arms[last].1)?;
        self.terminate(Term::Goto(join));
        self.start(join);
        Ok(())
    }

    pub(in crate::build) fn static_arm_get(&mut self, of: &Statics, arm: &StaticArm, span: Span) -> R<(RValue, Ty, Repr)> {
        if let Some((place, ty, repr)) = self.static_arm_place(of, arm, span)? {
            return Ok((RValue::Load(place), ty, repr));
        }
        match &arm.target {
            StaticTarget::Getter(getter) => {
                let args: Vec<Operand> = self.static_this(of, getter, span)?.into_iter().collect();
                let rv = self.user_call(getter.ll_name.clone(), args, getter.ret.clone(), getter.ret_repr);
                Ok((rv, getter.ret.clone(), getter.ret_repr))
            }
            StaticTarget::Method(key) => {
                let Some(sig) = self.a.fns.get(key).cloned() else {
                    return err(self.file, span, format!("the static method `{key}` has no body"));
                };
                if sig.receiver.is_some() {
                    let member = key.rsplit(".static.").next().unwrap_or(key);
                    return self.bound_static_method(of, key, member, &sig);
                }
                Ok(self.fn_as_value(key, &sig))
            }
            _ => err(self.file, span, "a static with no read half"),
        }
    }

    /// A static read through a class: a field's slot, a getter's call or a
    /// method as a value, whichever the nearest class declares. Nothing
    /// where the class has no static of the name.
    pub(in crate::build) fn static_get(
        &mut self,
        of: &Statics,
        prop: &str,
        want: Option<(Ty, Repr)>,
        span: Span,
    ) -> R<Option<(RValue, Ty, Repr)>> {
        let arms = self.a.static_arms(of.class(), prop, false, of.exact());
        let [first, rest @ ..] = &arms[..] else { return Ok(None) };
        if rest.is_empty() {
            return self.static_arm_get(of, first, span).map(Some);
        }
        let (ty, repr) = match want {
            Some(want) => want,
            None => match &first.target {
                StaticTarget::Global { field, .. } | StaticTarget::Slot { field, .. } => {
                    (field.ty.clone(), Repr::F64)
                }
                StaticTarget::Getter(getter) => (getter.ret.clone(), Repr::F64),
                StaticTarget::Method(key) => match self.a.fns.get(key) {
                    Some(sig) => (Ty::Fn(Arc::new(sig.as_value())), Repr::F64),
                    None => return Ok(None),
                },
                StaticTarget::Setter(_) => return Ok(None),
            },
        };
        let value = self.statics_value(of, span)?;
        let through = Statics::Value(value.clone(), of.class().to_string());
        let out = self.temp(ty.clone(), repr);
        let arms: Vec<(Vec<String>, StaticArm)> = arms.into_iter().map(|arm| (arm.classes.clone(), arm)).collect();
        self.class_arms(&value, &arms, |b, arm| {
            let (rv, t, r) = b.static_arm_get(&through, arm, span)?;
            let (rv, _, _) = b.convert(rv, t, r, &ty, repr);
            b.emit(StmtKind::Assign(Place::Local(out), rv));
            Ok(())
        })?;
        Ok(Some((RValue::Use(Operand::Copy(Place::Local(out))), ty, repr)))
    }

    /// The place a static field is at, where it is one field whichever class
    /// the value is: nothing where it is an accessor, or a class below
    /// declares it again, which `static_put` writes.
    pub(in crate::build) fn static_place(&mut self, of: &Statics, prop: &str, span: Span) -> R<Option<(Place, Ty, Repr)>> {
        let arms = self.a.static_arms(of.class(), prop, true, of.exact());
        match &arms[..] {
            [arm] => {
                self.own_static(arm, prop, span)?;
                self.static_arm_place(of, arm, span)
            }
            _ => Ok(None),
        }
    }

    /// A store lands on the class it went through, which in JavaScript
    /// gains the static as its own where it only inherited it. The checker
    /// refuses that where it sees it; a class declared after the store was
    /// typed is seen here.
    fn own_static(&self, arm: &StaticArm, prop: &str, span: Span) -> R<()> {
        let (StaticTarget::Global { owner, .. } | StaticTarget::Slot { owner, .. }) = &arm.target else {
            return Ok(());
        };
        match arm.classes.iter().find(|k| *k != owner) {
            None => Ok(()),
            Some(k) => err(
                self.file,
                span,
                format!(
                    "`{k}` inherits the static `{prop}` from `{owner}`, and a store through it makes \
                     `{prop}` a property of `{k}`'s own in JavaScript: a static written through a \
                     class that inherits it is not built"
                ),
            ),
        }
    }

    /// Whether a store into this static is a store into one place.
    pub(in crate::build) fn static_is_place(&self, class: &str, prop: &str, exact: bool) -> bool {
        matches!(
            &self.a.static_arms(class, prop, true, exact)[..],
            [arm] if matches!(arm.target, StaticTarget::Global { .. } | StaticTarget::Slot { .. })
        )
    }

    /// What a store into this static takes: the type the class itself
    /// declares, held the widest way any class the value may be holds it,
    /// so a number on its way to a class that keeps a double is not cut to
    /// the integer the class it is typed at keeps.
    pub(in crate::build) fn static_store_type(&self, class: &str, prop: &str, exact: bool) -> Option<(Ty, Repr)> {
        let taken = |target: &StaticTarget| match target {
            StaticTarget::Global { field, .. } | StaticTarget::Slot { field, .. } => {
                Some((field.ty.clone(), field.repr))
            }
            StaticTarget::Setter(setter) => Some((
                setter.params.first().cloned().unwrap_or(Ty::Num),
                setter.param_repr.first().copied().unwrap_or(Repr::F64),
            )),
            _ => None,
        };
        let (ty, repr) = taken(&self.a.static_target(class, prop, true)?)?;
        let narrow = self
            .a
            .static_arms(class, prop, true, exact)
            .iter()
            .all(|arm| taken(&arm.target).is_some_and(|(_, held)| held == repr));
        Some((ty, if narrow { repr } else { Repr::F64 }))
    }

    /// A value stored into a static through a class: into the field, or
    /// handed to the setter, of whichever class the value is.
    pub(in crate::build) fn static_put(
        &mut self,
        of: &Statics,
        prop: &str,
        value: Operand,
        (ty, repr): (Ty, Repr),
        span: Span,
    ) -> R<()> {
        let arms = self.a.static_arms(of.class(), prop, true, of.exact());
        let [first, rest @ ..] = &arms[..] else {
            return err(self.file, span, format!("`{}` has no static `{prop}` to write", of.class()));
        };
        if rest.is_empty() {
            return self.static_arm_put(of, first, value, (&ty, repr), span);
        }
        let class = self.statics_value(of, span)?;
        let through = Statics::Value(class.clone(), of.class().to_string());
        let arms: Vec<(Vec<String>, StaticArm)> = arms.into_iter().map(|arm| (arm.classes.clone(), arm)).collect();
        self.class_arms(&class, &arms, |b, arm| b.static_arm_put(&through, arm, value.clone(), (&ty, repr), span))
    }

    fn static_arm_put(&mut self, of: &Statics, arm: &StaticArm, value: Operand, (ty, repr): (&Ty, Repr), span: Span) -> R<()> {
        let prop = match &arm.target {
            StaticTarget::Global { field, .. } | StaticTarget::Slot { field, .. } => field.name.clone(),
            _ => String::new(),
        };
        self.own_static(arm, &prop, span)?;
        if let Some((place, held, held_repr)) = self.static_arm_place(of, arm, span)? {
            let (rv, _, _) = self.convert(RValue::Use(value), ty.clone(), repr, &held, held_repr);
            self.emit(StmtKind::Assign(place, rv));
            return Ok(());
        }
        let StaticTarget::Setter(setter) = &arm.target else {
            return err(self.file, span, "a static with no write half");
        };
        let want = setter.params.first().cloned().unwrap_or(Ty::Num);
        let want_repr = setter.param_repr.first().copied().unwrap_or(Repr::F64);
        let (rv, t, r) = self.convert(RValue::Use(value), ty.clone(), repr, &want, want_repr);
        let stored = self.materialise(rv, t, r);
        let mut args: Vec<Operand> = self.static_this(of, setter, span)?.into_iter().collect();
        args.push(stored);
        let rv = self.user_call(setter.ll_name.clone(), args, Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        Ok(())
    }

    /// A call to a static method through a class, or nothing where the name
    /// is not a method on every class the value may be.
    pub(in crate::build) fn static_call(
        &mut self,
        of: &Statics,
        prop: &str,
        c: &'a CallExpression<'a>,
        ty: Ty,
        repr: Repr,
    ) -> R<Option<(RValue, Ty, Repr)>> {
        let arms = self.a.static_arms(of.class(), prop, false, of.exact());
        let mut sigs: Vec<(Vec<String>, FnSig)> = Vec::new();
        for arm in &arms {
            let StaticTarget::Method(key) = &arm.target else { return Ok(None) };
            let Some(sig) = self.a.fns.get(key).cloned() else { return Ok(None) };
            sigs.push((arm.classes.clone(), sig));
        }
        let [(_, first), rest @ ..] = &sigs[..] else { return Ok(None) };
        if rest.is_empty() {
            let this = self.static_this(of, first, c.span)?;
            return self.call_static(first, this, c, ty, repr).map(Some);
        }
        // The arguments are evaluated once, as the class the value is typed
        // at declares them, and each arm hands them on as its own method
        // takes them.
        let Some(declared) = self.a.static_method(of.class(), prop) else { return Ok(None) };
        for (classes, sig) in &sigs {
            if sig.params.len() != declared.params.len()
                || sig.rest != declared.rest
                || sig.takes_argc() != declared.takes_argc()
            {
                return err(
                    self.file,
                    c.span,
                    format!(
                        "`{}` declares `{prop}` with another parameter list than `{}` does, and \
                         which is called is only known where the program runs: a static method \
                         overridden at a different arity is not built through a class value yet",
                        classes[0],
                        of.class()
                    ),
                );
            }
        }
        let value = self.statics_value(of, c.span)?;
        let through = Statics::Value(value.clone(), of.class().to_string());
        let args = self.args_for(c, &declared)?;
        let out = (ty != Ty::Void).then(|| self.temp(ty.clone(), repr));
        self.class_arms(&value, &sigs, |b, sig| {
            let mut given: Vec<Operand> = b.static_this(&through, sig, c.span)?.into_iter().collect();
            for (i, arg) in args.iter().enumerate() {
                let (Some(from), Some(to)) = (declared.params.get(i), sig.params.get(i)) else {
                    given.push(arg.clone());
                    continue;
                };
                let from_repr = declared.param_repr.get(i).copied().unwrap_or(Repr::F64);
                let to_repr = sig.param_repr.get(i).copied().unwrap_or(Repr::F64);
                let (rv, t, r) = b.convert(RValue::Use(arg.clone()), from.clone(), from_repr, to, to_repr);
                given.push(b.materialise(rv, t, r));
            }
            let ret = sig.call_result();
            let ret_repr = if sig.is_async || sig.is_generator { Repr::F64 } else { sig.ret_repr };
            let rv = b.user_call(sig.ll_name.clone(), given, ret.clone(), ret_repr);
            match out {
                Some(out) => {
                    let (rv, _, _) = b.convert(rv, ret, ret_repr, &ty, repr);
                    b.emit(StmtKind::Assign(Place::Local(out), rv));
                }
                None => b.emit(StmtKind::Eval(rv)),
            }
            Ok(())
        })?;
        let result = match out {
            Some(out) => RValue::Use(Operand::Copy(Place::Local(out))),
            None => RValue::Use(Operand::Const(Const::Undef)),
        };
        Ok(Some((result, ty, repr)))
    }

    /// A static method called from an entry that adapts its arguments: a
    /// view's slot over a class, the class the view holds being what the
    /// method takes as `this`.
    pub(in crate::build) fn adapter_static_call(
        &mut self,
        input: &super::lambda::AdapterInput<'_>,
        class: &str,
        member: &str,
        recv: Operand,
    ) -> R<(RValue, Ty, Repr)> {
        let of = Statics::Value(recv.clone(), class.to_string());
        let mut sigs: Vec<(Vec<String>, FnSig)> = Vec::new();
        for arm in self.a.static_arms(class, member, false, false) {
            let sig = match &arm.target {
                StaticTarget::Method(key) => self.a.fns.get(key).cloned(),
                _ => None,
            };
            let Some(sig) = sig else {
                return err(self.file, self.span, format!("`{}` has no static method `{member}` to call", arm.classes[0]));
            };
            sigs.push((arm.classes, sig));
        }
        let Some(declared) = self.a.static_method(class, member) else {
            return err(self.file, self.span, format!("`{class}` has no static method `{member}`"));
        };
        let answers = |sig: &FnSig| {
            if sig.is_async || sig.is_generator { (sig.call_result(), Repr::F64) } else { (sig.ret.clone(), sig.ret_repr) }
        };
        let span = self.span;
        let call = |b: &mut Self, sig: &FnSig| -> R<(RValue, Ty, Repr)> {
            let mut args: Vec<Operand> = b.static_this(&of, sig, span)?.into_iter().collect();
            let mut taken = sig.as_value();
            taken.this_param = None;
            args.extend(b.adapter_arguments(input, &taken, &sig.param_repr));
            if sig.takes_argc() {
                args.push(Operand::Copy(Place::Local(input.count)));
            }
            let (ret, repr) = answers(sig);
            Ok((b.call_with(Callee::Static(sig.ll_name.clone()), args, ret.clone(), repr), ret, repr))
        };
        if let [(_, only)] = &sigs[..] {
            return call(self, only);
        }
        let (ret, repr) = answers(&declared);
        let out = (ret != Ty::Void && ret != Ty::Never).then(|| self.temp(ret.clone(), repr));
        self.class_arms(&recv, &sigs, |b, sig| {
            let (rv, t, r) = call(b, sig)?;
            match out {
                Some(out) => {
                    let (rv, _, _) = b.convert(rv, t, r, &ret, repr);
                    b.emit(StmtKind::Assign(Place::Local(out), rv));
                }
                None => b.emit(StmtKind::Eval(rv)),
            }
            Ok(())
        })?;
        let result = match out {
            Some(out) => RValue::Use(Operand::Copy(Place::Local(out))),
            None => RValue::Use(Operand::Const(Const::Undef)),
        };
        Ok((result, ret, repr))
    }

    /// The static initialisers and static blocks of a class, run where the
    /// class is evaluated, in the order they are written and with the class
    /// as `this`.
    ///
    /// `value` is the constructor just made, for a class that keeps its
    /// statics there. A module's class is a value only where something reads
    /// it, so one is made only where an initialiser reads `this`.
    pub(in crate::build) fn static_inits(&mut self, class: &'a Class<'a>, key: &str, value: Option<Operand>) -> R<()> {
        let outer = self.this_local;
        let mut this = value.as_ref().and_then(Operand::local);
        for el in &class.body.body {
            let runs = match el {
                ClassElement::StaticBlock(_) => true,
                ClassElement::PropertyDefinition(p) => p.r#static,
                _ => false,
            };
            if !runs {
                continue;
            }
            let reads_this = crate::infer::static_element_reads_this(el);
            if reads_this && this.is_none() {
                this = self.statics_value(&Statics::Named(key.to_string()), class.span)?.local();
            }
            self.this_local = if reads_this { this } else { None };
            let built = self.static_init(el, key, value.as_ref(), class.span);
            self.this_local = outer;
            built?;
        }
        Ok(())
    }

    /// A class expression's value, once what evaluating it runs has run:
    /// the constructor just made, with its statics written on it. One with
    /// no static to initialise is the constructor as it was.
    pub(in crate::build) fn class_expression(
        &mut self,
        class: &'a Class<'a>,
        key: &str,
        (rv, ty, repr): (RValue, Ty, Repr),
    ) -> R<(RValue, Ty, Repr)> {
        let runs = class.body.body.iter().any(|el| match el {
            ClassElement::StaticBlock(_) => true,
            ClassElement::PropertyDefinition(p) => p.r#static,
            _ => false,
        });
        if !runs {
            return Ok((rv, ty, repr));
        }
        let value = self.into_temp(rv, ty.clone(), repr);
        // The name a class expression gives itself is bound inside its body,
        // which is where its initialisers are written.
        let named = class.id.as_ref().and_then(|id| self.sym_of(id)).zip(value.local());
        let shadowed = named.and_then(|(sym, local)| self.vars.insert(sym, local).map(|was| (sym, was)));
        let built = self.static_inits(class, key, Some(value.clone()));
        if let Some((sym, _)) = named {
            self.vars.remove(&sym);
        }
        if let Some((sym, was)) = shadowed {
            self.vars.insert(sym, was);
        }
        built?;
        Ok((RValue::Use(value), ty, repr))
    }

    fn static_init(&mut self, el: &'a ClassElement<'a>, key: &str, value: Option<&Operand>, span: Span) -> R<()> {
        let p = match el {
            ClassElement::StaticBlock(b) => {
                for st in &b.body {
                    self.stmt(st)?;
                }
                return Ok(());
            }
            ClassElement::PropertyDefinition(p) => p,
            _ => return Ok(()),
        };
        let Some(name) = self.key_name(&p.key) else { return Ok(()) };
        let Some(target) = self.a.static_target(key, &name, true) else { return Ok(()) };
        // The class just evaluated is this class and nothing below it, and
        // the constructor in hand is its own, so the field is its own slot.
        let (place, field) = match target {
            StaticTarget::Global { owner, field } => {
                (Place::Global(Analysis::static_global(&owner, &field.name)), field)
            }
            StaticTarget::Slot { owner, field, slot, .. } => {
                let Some(home) = value else {
                    return err(self.file, span, format!("`{owner}` keeps its statics on a constructor nothing made"));
                };
                let (env, shape) = self.class_slots(home, &owner, span)?;
                (Place::Field { base: env, index: slot, owner: FieldOwner::Env(shape) }, field)
            }
            _ => return Ok(()),
        };
        let rv = match &p.value {
            Some(e) => self.expr_as(e, &field.ty, field.repr)?.0,
            None => RValue::Use(zero_of(&field.ty, field.repr)),
        };
        self.emit(StmtKind::Assign(place, rv));
        Ok(())
    }

    /// What a static body of a class kept on its constructor value reaches
    /// through `this`: the captures of the evaluation that made the class
    /// the body was written in, and the class under its own name.
    ///
    /// The receiver is the class the call named, which may be one that
    /// extends this one, so the constructor this body belongs to is as many
    /// bases up as that class is below.
    pub(in crate::build) fn bind_static_environment(&mut self, class: &str, this: LocalId, span: Span) -> R<()> {
        let Some(local) = self.a.class_closures.get(class).cloned().filter(|c| !c.global) else {
            return Ok(());
        };
        if local.captures.is_empty() && local.binding.is_none() {
            return Ok(());
        }
        let value = Operand::Copy(Place::Local(this));
        let through = Statics::Value(value.clone(), class.to_string());
        let arms: Vec<(Vec<String>, (String, u32))> = self
            .a
            .home_arms(class, class)
            .into_iter()
            .map(|(classes, hops)| {
                let from = classes[0].clone();
                (classes, (from, hops))
            })
            .collect();
        let home = match &arms[..] {
            [] => return err(self.file, span, format!("`{class}` has no constructor to read its captures through")),
            [(_, (from, hops))] => self.class_home(&through, from, *hops, span)?,
            _ => {
                let ty = Ty::Fn(Arc::new(self.a.classes[class].constructor_type()));
                let out = self.temp(ty, Repr::F64);
                self.class_arms(&value, &arms, |b, (from, hops)| {
                    let home = b.class_home(&through, from, *hops, span)?;
                    b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(home)));
                    Ok(())
                })?;
                Operand::Copy(Place::Local(out))
            }
        };
        let (env, shape) = self.class_slots(&home, class, span)?;
        if let (Some(sym), Some(home)) = (local.binding, home.local()) {
            self.vars.insert(sym, home);
        }
        self.bind_environment(&local.captures, env, shape, self.a.class_capture_slot(class));
        Ok(())
    }

    /// Generate runtime static-property hooks (`ts.class.sget.<owner>` and
    /// `ts.class.shas.<owner>`) for a class constructor value so dynamic
    /// property reads and prototype-chain lookups (including dynamic subclasses
    /// such as `class User extends Schema.Class<User>("User")(...)`) observe
    /// declared static fields, getters, and methods with the actual receiver
    /// as `this`.
    pub(in crate::build) fn class_static_prop_hooks(
        &mut self,
        class: &str,
        span: Span,
    ) -> R<Option<(String, String)>> {
        let owner = self.a.static_level(class).to_string();
        if self.a.unbuilt_classes.contains(&owner) || self.a.shape_classes.contains(&owner) {
            return Ok(None);
        }
        if let Some(cached) = self.class_static_hooks.get(&owner) {
            return Ok(Some(cached.clone()));
        }
        let Some(ci) = self.a.classes.get(&owner).cloned() else {
            return Ok(None);
        };
        enum Entry {
            Field(String, StaticTarget),
            Getter(String, FnSig),
            Method(String, String, FnSig),
        }
        let mut seen: HashSet<String> = HashSet::default();
        let mut entries: Vec<Entry> = Vec::new();
        for f in &ci.statics {
            if f.name.starts_with('#') || !seen.insert(f.name.clone()) {
                continue;
            }
            if let Some(target) = self.a.static_target(&owner, &f.name, false) {
                match &target {
                    StaticTarget::Slot { owner: o, .. } | StaticTarget::Global { owner: o, .. }
                        if *o == owner =>
                    {
                        entries.push(Entry::Field(f.name.clone(), target));
                    }
                    _ => {}
                }
            }
        }
        let mut getter_names: Vec<&String> = ci.static_getters.keys().collect();
        getter_names.sort();
        for name in getter_names {
            if name.starts_with('#') || !seen.insert(name.clone()) {
                continue;
            }
            let key = &ci.static_getters[name];
            if let Some(sig) = self.a.fns.get(key).cloned()
                && !self.a.native_fns.contains_key(&sig.ll_name)
            {
                entries.push(Entry::Getter(name.clone(), sig));
            }
        }
        let mut method_names: Vec<&String> = ci.static_methods.keys().collect();
        method_names.sort();
        for name in method_names {
            if name.starts_with('#') || !seen.insert(name.clone()) {
                continue;
            }
            let key = &ci.static_methods[name];
            if let Some(sig) = self.a.fns.get(key).cloned()
                && !self.a.native_fns.contains_key(&sig.ll_name)
            {
                entries.push(Entry::Method(name.clone(), key.clone(), sig));
            }
        }
        if entries.is_empty() {
            return Ok(None);
        }
        let sget_sym = format!("ts.class.sget.{owner}");
        let shas_sym = format!("ts.class.shas.{owner}");
        self.class_static_hooks
            .insert(owner, (sget_sym.clone(), shas_sym.clone()));
        let ctor_ty = Ty::Fn(Arc::new(ci.constructor_type()));

        // 1. Build `ts.class.shas.<owner>(home, name) -> i64`
        {
            let saved = self.swap_out();
            let saved_unwind = std::mem::take(&mut self.unwind_entry);
            self.body = Body::new(shas_sym.clone(), (Ty::Num, Repr::Int));
            self.body.small = true;
            let _home = self.body.new_local(Ty::Undef, Repr::F64, None);
            let key = self.body.new_local(Ty::Str, Repr::F64, None);
            self.body.params.extend([_home, key]);
            let entry_bb = self.fresh();
            self.start_entry(entry_bb);
            let key_op = Operand::Copy(Place::Local(key));
            let hit_bb = self.fresh();
            for entry in &entries {
                let name = match entry {
                    Entry::Field(n, _) | Entry::Getter(n, _) | Entry::Method(n, _, _) => n,
                };
                let lit = Operand::Const(Const::Str(self.intern(name)));
                let eq = self.into_temp(
                    RValue::Binary(BinOp::Eq, key_op.clone(), lit),
                    Ty::Bool,
                    Repr::Int,
                );
                let next_bb = self.fresh();
                self.terminate(Term::If { cond: eq, then: hit_bb, else_: next_bb });
                self.start(next_bb);
            }
            self.terminate(Term::Return(Some(Operand::Const(Const::Int(0)))));
            self.start(hit_bb);
            self.terminate(Term::Return(Some(Operand::Const(Const::Int(1)))));
            let built = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
            self.unwind_entry = saved_unwind;
            self.swap_in(saved);
            self.extra.push(built);
        }

        // 2. Build `ts.class.sget.<owner>(home, recv, name) -> unknown`
        {
            let saved = self.swap_out();
            let saved_unwind = std::mem::take(&mut self.unwind_entry);
            self.body = Body::new(sget_sym.clone(), (Ty::Unknown, Repr::F64));
            let home_l = self.body.new_local(ctor_ty.clone(), Repr::F64, None);
            let recv_l = self.body.new_local(ctor_ty.clone(), Repr::F64, None);
            let key_l = self.body.new_local(Ty::Str, Repr::F64, None);
            self.body.params.extend([home_l, recv_l, key_l]);
            let entry_bb = self.fresh();
            self.start_entry(entry_bb);
            let home_op = Operand::Copy(Place::Local(home_l));
            let recv_op = Operand::Copy(Place::Local(recv_l));
            let key_op = Operand::Copy(Place::Local(key_l));
            let res = (|| -> R<()> {
                for entry in entries {
                    let name = match &entry {
                        Entry::Field(n, _) | Entry::Getter(n, _) | Entry::Method(n, _, _) => {
                            n.as_str()
                        }
                    };
                    let lit = Operand::Const(Const::Str(self.intern(name)));
                    let eq = self.into_temp(
                        RValue::Binary(BinOp::Eq, key_op.clone(), lit),
                        Ty::Bool,
                        Repr::Int,
                    );
                    let (hit_bb, next_bb) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: eq, then: hit_bb, else_: next_bb });
                    self.start(hit_bb);
                    let (val_rv, val_ty, val_repr) = match entry {
                        Entry::Field(_, StaticTarget::Slot { owner: o, field, slot, .. }) => {
                            let (env, shape) = self.class_slots(&home_op, &o, span)?;
                            (
                                RValue::Load(Place::Field {
                                    base: env,
                                    index: slot,
                                    owner: FieldOwner::Env(shape),
                                }),
                                field.ty,
                                field.repr,
                            )
                        }
                        Entry::Field(_, StaticTarget::Global { owner: o, field }) => (
                            RValue::Load(Place::Global(Analysis::static_global(&o, &field.name))),
                            field.ty,
                            field.repr,
                        ),
                        Entry::Field(_, _) => (
                            RValue::Use(Operand::Const(Const::Undef)),
                            Ty::Undef,
                            Repr::F64,
                        ),
                        Entry::Getter(_, sig) => {
                            let mut args = Vec::new();
                            if let Some(recv_ty) = &sig.receiver {
                                let (rv, t, r) = self.convert(
                                    RValue::Use(recv_op.clone()),
                                    ctor_ty.clone(),
                                    Repr::F64,
                                    recv_ty,
                                    Repr::F64,
                                );
                                args.push(self.materialise(rv, t, r));
                            }
                            let out_ty = sig.call_result();
                            let out_repr = if sig.is_async || sig.is_generator {
                                Repr::F64
                            } else {
                                sig.ret_repr
                            };
                            let rv = self.call_with(
                                Callee::Static(sig.ll_name.clone()),
                                args,
                                out_ty.clone(),
                                out_repr,
                            );
                            (rv, out_ty, out_repr)
                        }
                        Entry::Method(_, fn_key, msig) => {
                            if let Some(recv_ty) = msig.receiver.clone() {
                                let (rv, t, r) = self.convert(
                                    RValue::Use(recv_op.clone()),
                                    ctor_ty.clone(),
                                    Repr::F64,
                                    &recv_ty,
                                    Repr::F64,
                                );
                                let bound_this = self.materialise(rv, t, r);
                                let ll = recv_ty.ll_repr(Repr::F64);
                                let env_shape = if let Some(i) = self.envs.iter().position(|s| {
                                    s.len() == 1 && !s[0].cell && s[0].ll == ll && s[0].ty == recv_ty
                                }) {
                                    i as u32
                                } else {
                                    let i = self.envs.len() as u32;
                                    self.envs.push(vec![crate::mir::EnvSlot {
                                        ll,
                                        ty: recv_ty.clone(),
                                        cell: false,
                                    }]);
                                    i
                                };
                                let mut bound_sig = msig.as_value();
                                bound_sig.this_param = None;
                                let symbol = format!("ts.{fn_key}.bound_static.{env_shape}");
                                if self.lifted.insert(symbol.clone()) {
                                    let inner_saved = self.swap_out();
                                    let inner_unwind = std::mem::take(&mut self.unwind_entry);
                                    let (env, taken, count) = self.start_adapter_body(
                                        &symbol,
                                        &bound_sig,
                                        Ty::Undef,
                                        Some(env_shape),
                                    );
                                    let this_op = self.into_temp(
                                        RValue::Load(Place::Field {
                                            base: env,
                                            index: 0,
                                            owner: FieldOwner::Env(env_shape),
                                        }),
                                        recv_ty.clone(),
                                        Repr::F64,
                                    );
                                    let input = super::lambda::AdapterInput {
                                        sig: &bound_sig,
                                        taken: &taken,
                                        count,
                                    };
                                    let mut args = vec![this_op];
                                    args.extend(self.adapter_arguments(
                                        &input,
                                        &bound_sig,
                                        &msig.param_repr,
                                    ));
                                    if msig.takes_argc() {
                                        args.push(Operand::Copy(Place::Local(count)));
                                    }
                                    let (ret_ty, ret_repr) = if msig.is_async || msig.is_generator {
                                        (msig.call_result(), Repr::F64)
                                    } else {
                                        (msig.ret.clone(), msig.ret_repr)
                                    };
                                    let call_rv = self.call_with(
                                        Callee::Static(msig.ll_name.clone()),
                                        args,
                                        ret_ty.clone(),
                                        ret_repr,
                                    );
                                    let built = self.finish_adapter_body(
                                        call_rv,
                                        ret_ty,
                                        ret_repr,
                                        &bound_sig.ret,
                                    );
                                    self.unwind_entry = inner_unwind;
                                    self.swap_in(inner_saved);
                                    self.extra.push(built);
                                }
                                let closure_ty = Ty::Fn(Arc::new(bound_sig));
                                let closure_rv = RValue::Closure {
                                    func: symbol,
                                    env: vec![bound_this],
                                    env_shape,
                                    kind: ClosureKind::Fresh,
                                    function_kind: crate::ty::FunctionKind::NonConstructor,
                                };
                                (closure_rv, closure_ty, Repr::F64)
                            } else {
                                self.fn_as_value(&fn_key, &msig)
                            }
                        }
                    };
                    let (urv, ut, ur) = self.convert(val_rv, val_ty, val_repr, &Ty::Unknown, Repr::F64);
                    let out = self.materialise(urv, ut, ur);
                    self.terminate(Term::Return(Some(out)));
                    self.start(next_bb);
                }
                self.terminate(Term::Return(Some(Operand::Const(Const::Undef))));
                Ok(())
            })();
            let built = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
            self.unwind_entry = saved_unwind;
            self.swap_in(saved);
            res?;
            self.extra.push(built);
        }

        Ok(Some((sget_sym, shas_sym)))
    }
}
