//! Pass A: type every expression, bind variable types, report type errors.
//!
//! Statements and declarations. The expression half is [`super::expr`].

use super::*;

impl<'a> Infer<'a> {
    pub(super) fn typecheck(&mut self, program: &'a Program<'a>) {
        let tops = crate::loader::top_level(&program.body);
        for stmt in tops.iter().filter_map(|t| t.as_stmt()) {
            if let Statement::VariableDeclaration(d) = stmt {
                for decl in &d.declarations {
                    if let BindingPattern::BindingIdentifier(id) = &decl.id
                        && let Some(s) = self.binding_sym(id)
                    {
                        self.a.is_global.insert(s);
                    }
                }
            }
        }
        for top in &tops {
            match top {
                crate::loader::Top::Fn(f) => self.tc_function(f),
                crate::loader::Top::Class(c, name) => self.tc_class(c, name),
                // A generic arrow has no body to check here for the reason a
                // generic function has none: each set of type arguments a call
                // wrote is typed separately, from the queue `drain_instances`
                // walks.
                crate::loader::Top::Arrow(..) => {}
                crate::loader::Top::Stmt(other) => self.tc_stmt(other),
            }
        }
    }

    /// What a named function answers, where it did not say.
    ///
    /// A lambda has had this since it was written: the position it is written
    /// in names the type, or the first `return` does. A named function had
    /// neither and was `void` whatever it answered, so
    /// `function row(n: number) { return { n, sq: n * n }; }` could not be
    /// used at all. What that made awkward is exactly the thing this compiler
    /// is best at: an object with no interface declared for it and none
    /// needed, which is what every `JSON.stringify` of a result wants.
    ///
    /// The first `return` decides, which is the rule a lambda already follows.
    /// A second one of a different type is caught where the body is checked,
    /// against the type this settled on.
    pub(super) fn infer_returns(&mut self, body: &'a [Statement<'a>]) {
        let fns: Vec<&'a Function<'a>> =
            crate::loader::top_level(body).iter().filter_map(|t| t.as_fn()).collect();
        for f in fns {
            // A generator says what it yields in its annotation and answers
            // nothing, so there is nothing here to find.
            if f.return_type.is_some() || f.generator {
                continue;
            }
            let Some(id) = &f.id else { continue };
            let Some(name) = self.fn_key(id.name.as_str()).cloned() else { continue };
            // A body cannot say what it answers until its own parameters have
            // types. The round of `infer_params` that settles them is the one
            // that comes back here.
            if self.unsettled.contains(&name) {
                continue;
            }
            let Some(sig) = self.a.fns.get(&name).cloned() else { continue };
            if sig.ret != Ty::Void {
                continue;
            }
            let Some(fb) = &f.body else { continue };
            let quiet = std::mem::replace(&mut self.quiet, true);
            self.bind_params(&f.params, &sig.params);
            let prev = self.cur_fn.replace(FnKey::Free(name.clone()));
            let prev_async = std::mem::replace(&mut self.in_async, sig.is_async);
            let found = self.first_return_ty(&fb.statements);
            self.in_async = prev_async;
            self.cur_fn = prev;
            self.quiet = quiet;
            match found {
                Some(t) if t != Ty::Void && t != Ty::Never => {
                    if let Some(e) = self.a.fns.get_mut(&name) {
                        e.ret = t;
                    }
                }
                _ => {}
            }
        }
    }

    /// The same for a class's own members, which say what they answer as
    /// plainly as a function does and had nowhere to say it.
    ///
    /// A method with no return annotation answered `void` and a getter was
    /// refused for having none, so `get free() { return this.permits -
    /// this.taken }` needed the number written down twice. The signature is
    /// built where the class is declared, before any body is typed, which is
    /// why this is a round of `infer_params` and not a line there.
    ///
    /// Only where the member said nothing and the body says something. A
    /// `void` answer leaves the signature alone, so a method that returns
    /// nothing is what it always was.
    pub(super) fn infer_member_returns(&mut self, body: &'a [Statement<'a>]) {
        let classes: Vec<(&'a Class<'a>, &'a str)> =
            crate::loader::top_level(body).iter().filter_map(|t| t.as_class()).collect();
        for (class, local) in classes {
            let Some(key) = self.class_key(local).cloned() else { continue };
            for el in &class.body.body {
                let ClassElement::MethodDefinition(m) = el else { continue };
                if m.value.return_type.is_some() || m.value.generator || m.r#static {
                    continue;
                }
                let Some(pname) = crate::infer::prop_name(&m.key) else { continue };
                let Some(fb) = &m.value.body else { continue };
                let is_get = m.kind == MethodDefinitionKind::Get;
                if !is_get && m.kind != MethodDefinitionKind::Method {
                    continue;
                }
                let Some(info) = self.a.classes.get(&key) else { continue };
                let table = if is_get { &info.getters } else { &info.methods };
                let Some(sig) = table.get(&pname).cloned() else { continue };
                // A getter with nothing written answers the recovery type, an
                // error having been reported where the class was declared; a
                // method answers `void`. Either is a member that said nothing.
                if !matches!(sig.ret, Ty::Void | Ty::Error) {
                    continue;
                }
                let quiet = std::mem::replace(&mut self.quiet, true);
                self.bind_params(&m.value.params, &sig.params);
                self.this_sym.push(Ty::Class(key.clone()));
                let prev_async = std::mem::replace(&mut self.in_async, sig.is_async);
                let found = self.first_return_ty(&fb.statements);
                self.in_async = prev_async;
                self.this_sym.pop();
                self.quiet = quiet;
                let Some(t) = found else { continue };
                if t == Ty::Void || t == Ty::Never || t == Ty::Error {
                    continue;
                }
                let Some(info) = self.a.classes.get_mut(&key) else { continue };
                let table =
                    if is_get { &mut info.getters } else { &mut info.methods };
                if let Some(e) = table.get_mut(&pname) {
                    e.ret = t;
                }
            }
            // And a field whose type only its initialiser knows. Held where
            // the class was declared, because typing an arbitrary expression
            // there asks about files this pass has not reached; by here every
            // one of them is declared and the question is ordinary. The layout
            // is sorted by name and every slot is one word, so filling a type
            // now moves no offset.
            for el in &class.body.body {
                let ClassElement::PropertyDefinition(p) = el else { continue };
                if p.r#static || p.type_annotation.is_some() {
                    continue;
                }
                let Some(init) = &p.value else { continue };
                // A generic arrow has type parameters with no scope here to
                // bind them in, and reading one would answer an unknown type
                // named `T` where the field message is the one a reader can
                // act on. `tests/types/x_field_arrow_generic.ts` pins it.
                let generic = match init {
                    Expression::ArrowFunctionExpression(a) => a.type_parameters.is_some(),
                    Expression::FunctionExpression(f) => f.type_parameters.is_some(),
                    _ => false,
                };
                if generic {
                    continue;
                }
                let Some(fname) = self.key_name(&p.key) else { continue };
                let Some(info) = self.a.classes.get(&key) else { continue };
                let Some((at, f)) = info.field(&fname) else { continue };
                if !matches!(f.ty, Ty::Error) {
                    continue;
                }
                let quiet = std::mem::replace(&mut self.quiet, true);
                self.this_sym.push(Ty::Class(key.clone()));
                let t = self.in_body_elsewhere(init, None);
                self.this_sym.pop();
                self.quiet = quiet;
                if matches!(t, Ty::Error | Ty::Never) || t == PENDING {
                    continue;
                }
                let Some(info) = self.a.classes.get_mut(&key) else { continue };
                if let Some(slot) = info.fields.get_mut(at) {
                    slot.ty = t;
                }
            }
        }
    }

    /// What a parameter is, where it did not say, from the calls that reach it.
    ///
    /// The dual of `infer_returns` above, and it exists for somebody else's
    /// package rather than for anything written here. `tsc` erases every
    /// annotation into the `.js` and re-declares only the exports into the
    /// `.d.ts`, so a published `dist` describes about a quarter of its
    /// functions and the rest are described nowhere but at the calls that hand
    /// them arguments. This being a whole-program compiler, every one of those
    /// is in hand by construction, which is the assumption an ordinary
    /// TypeScript checker cannot make.
    ///
    /// Types travel forward from a boundary that is already known rather than
    /// out of a constraint system: the declaration pins the exported
    /// signatures, and each round settles the helpers reached from whatever
    /// settled last. A call written inside a function whose own parameters are
    /// still unknown says nothing yet, so the round that settles that function
    /// is the round that hears it. That is also why this terminates: a round
    /// either settles a function or the walk stops, and the set of unsettled
    /// functions only ever shrinks.
    ///
    /// Where it cannot settle, for any reason at all, the parameter keeps the
    /// diagnostic it has today. That is what makes the whole thing additive:
    /// nothing here can touch a type that was written down, and a parameter
    /// with no annotation is an error before this runs, so no program that
    /// compiles today reaches any of it.
    pub(super) fn infer_params(&mut self) {
        if self.pending.is_empty() && !self.empties {
            return;
        }
        let quiet = std::mem::replace(&mut self.quiet, true);
        let file = self.file;
        self.probing = true;
        // Bounded rather than run out, which is what `perry` does to a
        // dynamic-import fold: a chain of helpers deeper than this is refused
        // by name instead of searched for, and the refusal costs nothing
        // because it is the diagnostic that was going to be printed anyway.
        for _ in 0..PARAM_DEPTH {
            // What settled last round can now say what it returns, and that is
            // the type of an argument at this round's call sites. Parameters
            // and returns are mutually recursive, so they settle in one walk
            // rather than in two loops.
            for f in self.code.clone() {
                self.file = f;
                let body = &self.graph.unit(f).program.body;
                self.infer_returns(body);
            }
            // Each round starts from nothing rather than adding to the last,
            // because the last was made with less: a call site read before the
            // function it calls had a return type answers `never`, and keeping
            // that beside a later round's real answer would read as two call
            // sites disagreeing. Every settled body is walked every round, so
            // nothing is lost by forgetting.
            for p in &mut self.pending {
                for s in &mut p.slots {
                    s.seen = None;
                    s.clash = None;
                }
            }
            // A container settles from the names around its writes, and those
            // are worth what the last round made of them, so this starts over
            // too and the two drive one loop. A round that moves neither has
            // nothing left to read.
            let was = std::mem::take(&mut self.container);
            for f in self.code.clone() {
                self.file = f;
                let p = self.graph.unit(f).program;
                self.typecheck(p);
            }
            let settled = self.settle();
            if !settled && self.container == was {
                break;
            }
        }
        self.probing = false;
        self.quiet = quiet;
        for p in std::mem::take(&mut self.pending) {
            self.file = p.file;
            for s in &p.slots {
                match (&s.clash, &s.seen) {
                    (Some((a, b)), _) => {
                        let (a, b) = (self.a.show(a).to_string(), self.a.show(b).to_string());
                        self.err(
                            s.span,
                            format!(
                                "parameter needs a type annotation: its call sites pass `{a}` and `{b}`"
                            ),
                        );
                    }
                    (None, None) => self.err(s.span, "parameter needs a type annotation"),
                    (None, Some(_)) => {}
                }
            }
        }
        self.file = file;
    }

    /// Writes back every function whose parameters now all have one answer,
    /// and says whether any did. Walks `pending` in declaration order, so what
    /// it settles does not depend on how a hash map happens to iterate.
    fn settle(&mut self) -> bool {
        let mut moved = false;
        let mut waiting = Vec::new();
        for p in std::mem::take(&mut self.pending) {
            let done = p.slots.iter().all(|s| s.seen.is_some() && s.clash.is_none());
            if !done {
                waiting.push(p);
                continue;
            }
            if let Some(sig) = self.a.fns.get_mut(&p.key) {
                for s in &p.slots {
                    let Some(t) = s.seen.clone() else { continue };
                    // `x?` was `T | undefined` before anything said what `T`
                    // was, and it still is.
                    sig.params[s.at] = match sig.params[s.at].nullish() {
                        Some(n) => Ty::Opt(Box::new(t), n),
                        None => t,
                    };
                }
            }
            self.unsettled.remove(&p.key);
            moved = true;
        }
        self.pending = waiting;
        moved
    }

    /// Files a function's parameters as waiting on their call sites.
    pub(super) fn defer_params(&mut self, key: String, missing: Vec<(usize, Span)>) {
        let slots =
            missing.into_iter().map(|(at, span)| Slot { at, span, seen: None, clash: None }).collect();
        self.unsettled.insert(key.clone());
        self.pending.push(Pending { key, file: self.file, slots });
    }

    /// What one call site says the parameters of a function with none are.
    ///
    /// Every site has to agree. A second site passing something else is a
    /// refusal rather than a union: a union nobody wrote down is a guess, and
    /// the alternative to a divergence here is stopping.
    ///
    /// A wrong answer here cannot get further than a refusal either. Every
    /// type this can be given that the author did not mean comes from a
    /// fallback the checker left behind after a diagnostic, and the pass that
    /// reports diagnostics runs over the same bodies afterwards with nothing
    /// suppressed. So the program stops; it stops saying the wrong thing.
    pub(super) fn observe_args(&mut self, key: &str, c: &'a CallExpression<'a>) {
        let seen: Vec<Option<Ty>> = c
            .arguments
            .iter()
            .map(|a| {
                let e = a.as_expression()?;
                // `f([])` says nothing about what `f` takes: the container is
                // empty and the position it is going into is the very thing
                // being worked out. Left to type itself it answers with the
                // fallback the refusal leaves behind, which then reads as a
                // call site insisting on `number[]`.
                (!empty_container(e)).then(|| self.tc_expr(e, None))
            })
            .collect();
        let Some(p) = self.pending.iter_mut().find(|p| p.key == key) else { return };
        for slot in &mut p.slots {
            let Some(Some(got)) = seen.get(slot.at) else { continue };
            // `never` is a `throw`, and it is also what a call to a function
            // that has not settled answers. `void` is a function that answers
            // nothing. Neither describes a value, so neither is evidence, and
            // a parameter left without any is refused.
            if matches!(got, Ty::Never | Ty::Void) {
                continue;
            }
            // `f("count")` says the parameter is a `string`. Keeping the
            // literal would break at the second call site and buys nothing:
            // what a literal type decides is a union, and a union is refused
            // here anyway.
            let got = got.widen_lits();
            match &slot.seen {
                None => slot.seen = Some(got),
                Some(prev) if *prev == got => {}
                Some(prev) => {
                    if slot.clash.is_none() {
                        slot.clash = Some((prev.clone(), got));
                    }
                }
            }
        }
    }

    fn tc_function(&mut self, f: &'a Function<'a>) {
        let Some(id) = &f.id else { return };
        // A generic one has no signature and no body of its own: each set of
        // type arguments a call site asked for is typed separately, from the
        // queue `drain_instances` walks.
        if f.type_parameters.is_some() {
            return;
        }
        let Some(name) = self.fn_key(id.name.as_str()).cloned() else { return };
        // An overload signature has no body on purpose: what runs is the
        // implementation beside it, which is walked in its own turn.
        if f.body.is_none() && self.a.overloads.contains_key(&name) {
            return;
        }
        // Same rule while parameters are being settled: what this body's calls
        // pass on is only worth hearing once the body's own parameters are
        // decided. It is walked on the round after that.
        if self.probing && self.unsettled.contains(&name) {
            return;
        }
        let sig = self.a.fns[&name].clone();
        self.tc_body_of(GenericSyntax::Fn(f), &name, &sig);
    }

    /// One function body, against the signature it is being compiled for.
    ///
    /// Separate from `tc_function` because an instantiation names a signature
    /// the declaration does not: two of them are the same syntax and two
    /// different sets of types, so what the body is checked against comes from
    /// the caller.
    pub(super) fn tc_body_of(&mut self, f: GenericSyntax<'a>, name: &str, sig: &FnSig) {
        let name = name.to_string();
        let sig = sig.clone();
        // A body knows nothing about the paths another body narrowed, and a
        // block no longer unwinds what it proved, so this is where the slate
        // is cleared.
        let outer = std::mem::take(&mut self.narrowed);
        self.bind_params(f.params(), &sig.params);
        let prev = self.cur_fn.replace(FnKey::Free(name));
        let prev_yield = std::mem::replace(
            &mut self.yield_ty,
            sig.is_generator.then(|| sig.yields.clone()),
        );
        let prev_async = std::mem::replace(&mut self.in_async, sig.is_async);
        match f.body() {
            Some(LamBody::Block(body)) => {
                self.tc_seq(&body.statements);
                let answered = {
                    let ex = self.exhaustive_in(self.file);
                    always_returns(&body.statements, &ex)
                };
                if !voidable_ret(&sig.ret) && !answered {
                    self.err(f.span(), "not all code paths return a value");
                }
            }
            // A concise arrow answers with its expression, so there is no path
            // that fails to return and the hint is the declared result.
            Some(LamBody::Expr(e)) => {
                let want = sig.ret.clone();
                if want == Ty::Void {
                    self.tc_expr(e, None);
                } else {
                    let got = self.tc_expr(e, Some(&want));
                    self.check_assign(e.span(), &got, &want);
                }
            }
            None => self.err(f.span(), "function needs a body"),
        }
        self.yield_ty = prev_yield;
        self.in_async = prev_async;
        self.cur_fn = prev;
        self.narrowed = outer;
    }

    fn tc_class(&mut self, class: &'a Class<'a>, name: &str) {
        // A generic one has no members and no layout of its own: each set of
        // type arguments something wrote is typed separately, from the queue
        // `drain_class_instances` walks.
        if class.type_parameters.is_some() {
            return;
        }
        let Some(cname) = self.class_key(name).cloned() else { return };
        self.tc_class_body(class, &cname);
    }

    /// One class body, against the name its members were read into.
    ///
    /// Separate from `tc_class` because an instantiation names a class the
    /// declaration does not: two of them are one piece of syntax and two sets
    /// of types, so what the bodies are checked against comes from the caller.
    /// One method body, against the signature it is being compiled for.
    ///
    /// Separate from `tc_class_body` for the reason `tc_body_of` is separate
    /// from `tc_function`: an instantiation names a member the declaration
    /// does not, so what the body is checked against comes from the caller.
    pub(super) fn tc_method_body(
        &mut self,
        m: &'a MethodDefinition<'a>,
        cname: &str,
        member: &str,
        sig: &FnSig,
    ) {
        let f = &m.value;
        let Some(b) = &f.body else { return };
        let outer = std::mem::take(&mut self.narrowed);
        self.this_sym.push(Ty::Class(cname.to_string()));
        self.cur_class = Some(cname.to_string());
        self.bind_params(&f.params, &sig.params);
        let prev = self
            .cur_fn
            .replace(FnKey::Method(cname.to_string(), member.to_string()));
        let prev_yield = std::mem::replace(
            &mut self.yield_ty,
            sig.is_generator.then(|| sig.yields.clone()),
        );
        let prev_async = std::mem::replace(&mut self.in_async, sig.is_async);
        self.tc_seq(&b.statements);
        let answered = {
            let ex = self.exhaustive_in(self.file);
            always_returns(&b.statements, &ex)
        };
        if !voidable_ret(&sig.ret) && !answered {
            self.err(m.span, "not all code paths return a value");
        }
        self.yield_ty = prev_yield;
        self.in_async = prev_async;
        self.cur_fn = prev;
        self.cur_class = None;
        self.this_sym.pop();
        self.narrowed = outer;
    }

    pub(super) fn tc_class_body(&mut self, class: &'a Class<'a>, cname: &str) {
        let cname = cname.to_string();
        // What one member proved about `this` says nothing about the next: a
        // method runs when it is called, not after whichever member happens to
        // be written above it. Without this, `set(x) { this.v = x }` narrowed
        // `this.v` to a `string` and every member after it read one, so a
        // sibling returning `this.v` as a `string` was accepted and answered
        // null. A body of its own clears the slate the same way in
        // `tc_body_of`; a class member had no such place until there were two
        // instantiations of one class to walk and the leak crossed them.
        let outer = std::mem::take(&mut self.narrowed);
        for el in &class.body.body {
            if let ClassElement::PropertyDefinition(p) = el
                && let Some(v) = &p.value
            {
                let name = self.key_name(&p.key);
                // A static initialiser runs with the class as `this`, not
                // an instance, so nothing here binds one.
                if p.r#static {
                    let want = name
                        .and_then(|n| self.a.static_field(&cname, &n))
                        .map(|(_, f)| f.ty);
                    let got = self.tc_expr(v, want.as_ref());
                    if let Some(w) = want {
                        self.check(v.span(), &got, &w);
                    }
                    continue;
                }
                let want =
                    name.and_then(|n| self.a.classes[&cname].field(&n).map(|(_, f)| f.ty.clone()));
                self.this_sym.push(Ty::Class(cname.clone()));
                // A field initialiser is written here and runs in the
                // constructor, the way a parameter's default runs in the
                // callee, so a module binding it names is captured by that
                // body. Without the mark `class H { f = X }` left `X` in
                // `main`'s frame and the constructor had no way to reach it.
                let got = self.in_body_elsewhere(v, want.as_ref());
                self.this_sym.pop();
                if let Some(w) = want {
                    self.check(v.span(), &got, &w);
                }
            }
        }
        for el in &class.body.body {
            if let ClassElement::StaticBlock(b) = el {
                // A static block sees the class's statics and nothing of an
                // instance, which is what `this_sym` staying empty says.
                self.cur_class = Some(cname.clone());
                self.tc_seq(&b.body);
                self.cur_class = None;
                continue;
            }
            let ClassElement::MethodDefinition(m) = el else { continue };
            let saved = std::mem::take(&mut self.narrowed);
            self.tc_class_member(m, &cname);
            self.narrowed = saved;
        }
        self.narrowed = outer;
    }

    fn tc_class_member(&mut self, m: &'a MethodDefinition<'a>, cname: &str) {
        let cname = cname.to_string();
        {
            let f = &m.value;
            if m.r#static {
                let Some(mname) = crate::infer::member_name(&self.a, &m.key) else { return };
                let Some(key) = self.a.static_key(&cname, &mname) else { return };
                // A generic static has no signature under that key: it is one
                // body per set of type arguments, typed from the instance
                // queue like any other generic function.
                let Some(sig) = self.a.fns.get(&key).cloned() else { return };
                self.bind_params(&f.params, &sig.params);
                let prev = self.cur_fn.replace(FnKey::Free(key));
                let prev_yield = std::mem::replace(
                    &mut self.yield_ty,
                    sig.is_generator.then(|| sig.yields.clone()),
                );
                let prev_async = std::mem::replace(&mut self.in_async, sig.is_async);
                if let Some(b) = &f.body {
                    self.tc_seq(&b.statements);
                    let answered = {
                        let ex = self.exhaustive_in(self.file);
                        always_returns(&b.statements, &ex)
                    };
                    if !voidable_ret(&sig.ret) && !answered {
                        self.err(m.span, "not all code paths return a value");
                    }
                }
                self.yield_ty = prev_yield;
                self.in_async = prev_async;
                self.cur_fn = prev;
                return;
            }
            self.this_sym.push(Ty::Class(cname.clone()));
            self.cur_class = Some(cname.clone());
            match m.kind {
                MethodDefinitionKind::Constructor => {
                    let params = self.a.classes[&cname].ctor.clone().unwrap_or_default();
                    self.bind_params(&f.params, &params);
                    let prev = self.cur_fn.replace(FnKey::Ctor(cname));
                    if let Some(b) = &f.body {
                        self.tc_seq(&b.statements);
                    }
                    self.cur_fn = prev;
                }
                MethodDefinitionKind::Method => {
                    let Some(mname) = crate::infer::member_name(&self.a, &m.key) else { return };
                    // A method with type parameters of its own has no entry
                    // under the name it was written as, and no body to check
                    // until a call says what the parameters are. Each
                    // instantiation is typed from `drain_methods` instead.
                    let Some(sig) = self.a.classes[&cname].methods.get(&mname).cloned()
                    else {
                        self.cur_class = None;
                        self.this_sym.pop();
                        return;
                    };
                    self.bind_params(&f.params, &sig.params);
                    let prev = self.cur_fn.replace(FnKey::Method(cname, mname));
                    // What a generator member hands over, which is what its
                    // `yield` is checked against. Without it a `yield` in a
                    // method was outside every generator there was.
                    let prev_yield = std::mem::replace(
                        &mut self.yield_ty,
                        sig.is_generator.then(|| sig.yields.clone()),
                    );
                    let prev_async = std::mem::replace(&mut self.in_async, sig.is_async);
                    if let Some(b) = &f.body {
                        self.tc_seq(&b.statements);
                        let answered = {
                            let ex = self.exhaustive_in(self.file);
                            always_returns(&b.statements, &ex)
                        };
                        if !voidable_ret(&sig.ret) && !answered {
                            self.err(m.span, "not all code paths return a value");
                        }
                    }
                    self.yield_ty = prev_yield;
                    self.in_async = prev_async;
                    self.cur_fn = prev;
                }
                MethodDefinitionKind::Get | MethodDefinitionKind::Set => {
                    let Some(pname) = prop_name(&m.key) else {
                        self.cur_class = None;
                        self.this_sym.pop();
                        return;
                    };
                    let table = if m.kind == MethodDefinitionKind::Get {
                        self.a.classes[&cname].getters.get(&pname).cloned()
                    } else {
                        self.a.classes[&cname].setters.get(&pname).cloned()
                    };
                    let Some(sig) = table else {
                        self.cur_class = None;
                        self.this_sym.pop();
                        return;
                    };
                    self.bind_params(&f.params, &sig.params);
                    let prev = self
                        .cur_fn
                        .replace(FnKey::Method(cname, format!("$acc.{pname}")));
                    if let Some(b) = &f.body {
                        self.tc_seq(&b.statements);
                    }
                    self.cur_fn = prev;
                }
            }
            self.cur_class = None;
            self.this_sym.pop();
        }
    }

    pub(super) fn bind_params(&mut self, params: &'a FormalParameters<'a>, tys: &[Ty]) {
        for (p, ty) in params.items.iter().zip(tys) {
            // A default value is an ordinary expression and needs typing, both
            // to check it and so codegen knows its representation.
            //
            // Through `in_body_elsewhere`, which is what marks a module binding
            // the default names as captured: the default runs inside the
            // callee, so `const SIZE = 16` read by `f(n = SIZE)` has to be a
            // module global rather than a slot in `main`'s frame. Two of the
            // three paths that type a default already went through it and this
            // one did not, so a default naming a `const` nothing else read was
            // refused by the MIR builder.
            if let Some(init) = &p.initializer {
                let want = ty.inner().clone();
                let got = self.in_body_elsewhere(init, Some(&want));
                self.check_assign(init.span(), &got, &want);
            }
            self.bind_pattern(&p.pattern, ty.clone(), true);
        }
        // The rest is the last type, and it is an ordinary array binding.
        if let (Some(rest), Some(ty)) = (&params.rest, tys.get(params.items.len())) {
            self.bind_pattern(&rest.rest.argument, ty.clone(), true);
        }
    }

    pub(super) fn check(&mut self, span: Span, got: &Ty, want: &Ty) {
        self.check_assign(span, got, want);
    }

    /// An element that disagrees with the one the literal started with.
    ///
    /// Not an assignment: nothing here was assigned, and what the element is
    /// measured against is a sibling rather than an annotation. An array is
    /// one type, so a literal whose elements differ has no element type at
    /// all, and naming both is what says where the other one came from.
    ///
    /// `Promise.all([Promise.resolve(1), Promise.resolve("x")])` is the shape
    /// that reaches this most often. TypeScript answers a tuple there because
    /// its own signature captures the argument; `NEXT-CONCURRENCY.md` has why
    /// that is not what this table does and what it would cost.
    pub(super) fn check_element(&mut self, at: Span, got: &Ty, want: &Ty) {
        if self.compatible(got, want) {
            return;
        }
        let (g, w) = (self.a.show(got).to_string(), self.a.show(want).to_string());
        self.err(
            at,
            format!(
                "an array literal holds one type, and this one holds `{w}` and `{g}`; \
                 annotate it as a tuple where the elements are meant to differ"
            ),
        );
    }

    /// Structural compatibility. Shapes match when their field lists match,
    /// which is decidable because field order is canonical.
    pub fn compatible(&self, got: &Ty, want: &Ty) -> bool {
        if sub_member(&self.a, got, want) {
            return true;
        }
        if got.assignable_to(want) {
            return true;
        }
        // Only a layout can be the one that comes back round, so the rest
        // pays nothing for this.
        let cyclic = matches!(
            (got.inner(), want.inner()),
            (Ty::Shape(_) | Ty::Iface(_), Ty::Shape(_) | Ty::Iface(_))
        );
        if !cyclic {
            return self.compatible_inner(got, want);
        }
        let key = (got.clone(), want.clone());
        if !self.assuming.borrow_mut().insert(key.clone()) {
            return true;
        }
        let answer = self.compatible_inner(got, want);
        self.assuming.borrow_mut().remove(&key);
        answer
    }

    /// A member the target does not name, held under one that it does.
    ///
    /// `string | Buffer` into `string | Uint8Array` is the case: `tsc` takes
    /// it, node's `Buffer` being a `Uint8Array`, and this used to refuse it
    /// while accepting the same widening outside a union. What makes it sound
    /// is the slot: two members that share one are the same word in the cell,
    /// so the conversion is `SumRetag` renumbering a tag and never a move.
    /// A member whose slot differs is refused here rather than retagged into
    /// a cell that means something else.
    fn member_widens(&self, got: &Ty, want: &Ty, m: &Ty, ys: &[Ty]) -> bool {
        let (Some(f), Some(t)) = (self.a.tagged_slots(got), self.a.tagged_slots(want)) else {
            return false;
        };
        let Some((_, ms, _)) = f.iter().find(|(n, _, _)| n == m) else {
            return false;
        };
        ys.iter().any(|y| {
            m.assignable_to(y) && t.iter().any(|(n, s, _)| n == y && s == ms)
        })
    }

    fn compatible_inner(&self, got: &Ty, want: &Ty) -> bool {
        match (got, want) {
            // `undefined` is assignable to `void` and not the other way round,
            // which is TypeScript's own rule. A `Promise<void>` settles with
            // exactly that value, so `resolve(undefined)` is what tsc accepts
            // beside `resolve()`, and only the second used to compile here.
            (Ty::Undef, Ty::Void) => true,
            // A `File` is a `Blob` in the standard, and it is one here too:
            // the same object with two more fields, so everything that takes a
            // blob takes a file and needs no conversion to do it. Not the
            // other way round, which is what keeps `blob.name` unwritable.
            (Ty::File, Ty::Blob) => true,
            // A member of a union is a value of it. Nothing goes the other
            // way: which member a union holds is not known until it narrows.
            // Every property of the literal has to be a value the record
            // holds. The layout is thrown away by the conversion, so what is
            // checked here is the field types and nothing about offsets.
            // Every property has to be a value the record holds. A read of a
            // record answers `V | undefined` here, `noUncheckedIndexedAccess`
            // being the default, so a property that may be absent is one it
            // holds too: `{ all: boolean | undefined }` is a
            // `Record<string, boolean>` read the way this compiler reads one.
            // A record of a narrower value type is one of the wider, which is
            // what `tsc` says and what a table of literals read as
            // `Record<string, string>` needs. Only where the two share a slot,
            // so the map the pointer names is read the same way through either
            // view; the hole this leaves is `tsc`'s own, a write through the
            // wider view storing something the narrower one would not have
            // taken, and it is a wrong string rather than a wrong layout.
            (Ty::Dict(a), Ty::Dict(b)) => {
                // Literal types widened before the slot question, because a
                // literal string is held exactly as a string and a set of them
                // exactly as one value of it: `same_slot` asks `counting_ops`,
                // which names no pair for either and would answer that a
                // `Record<string, "x" | "y">` is read differently from a
                // `Record<string, string>`.
                self.compatible(a, b)
                    && self.same_slot(&a.widen_lits(), &b.widen_lits())
            }
            (Ty::Shape(i), Ty::Dict(v)) => {
                let want = (**v).clone().opt();
                self.a
                    .shapes[*i as usize]
                    .fields
                    .clone()
                    .iter()
                    .all(|f| self.compatible(&f.ty, &want))
            }
            (Ty::Shape(i), Ty::Union(u)) => self.a.unions[*u as usize]
                .members
                .iter()
                .any(|(_, o)| *o == FieldOwner::Shape(*i)),
            // A class is a member the same way a shape is, which is what
            // `type AST = Declaration | Null | ...` needs of every arm.
            (Ty::Class(c), Ty::Union(u)) => self.a.unions[*u as usize]
                .members
                .iter()
                .any(|(_, o)| *o == FieldOwner::Class(c.clone())),
            // Every member of one sum has to be a member of the other, and
            // then the value needs no work at all: the tag in its cell is the
            // member's own and means the same thing in both.
            (Ty::Sum(_) | Ty::Unknown, Ty::Sum(_) | Ty::Unknown) => {
                match (self.a.tagged_members(got), self.a.tagged_members(want)) {
                    (Some(xs), Some(ys)) => xs.iter().all(|m| {
                        ys.contains(m)
                            || (*want == Ty::Unknown
                                && crate::ty::unknown_member_for(m)
                                    .is_some_and(|u| ys.contains(&u)))
                            || self.member_widens(got, want, m, &ys)
                    }),
                    _ => false,
                }
            }
            // An optional goes into an optional whose absence covers it and
            // whose inner type accepts what it holds. `boolean | undefined`
            // into `string | boolean | undefined` is the member widening with
            // the same absence either side, and the absence travels as the
            // null pointer in both.
            (Ty::Opt(gi, gn), Ty::Opt(wi, wn))
                if (!gn.null || wn.null) && (!gn.undef || wn.undef) =>
            {
                self.compatible(gi, wi)
            }
            // An `unknown` holds an array under one tag and a record under
            // another whatever their elements are: the tag says which of the
            // two shapes it is and nothing about what is inside, and the
            // container carries the word that says what its slots mean. So
            // widening one moves nothing, which is what makes a
            // `string | number | boolean | string[]` into an `unknown` a
            // change of tag rather than a walk.
            //
            // A container whose elements have no such word is refused here.
            // Reading one back would have to guess, and the alternative to a
            // divergence is stopping.
            (Ty::Array(e) | Ty::Dict(e), Ty::Unknown) => crate::ty::describable(e),
            // Everything else the allocator hands out crosses as a described
            // box: sixteen bytes holding the type's compile-time id and the
            // value. The value itself goes in, so `caught === thrown` is the
            // comparison it looks like, and the id is what `typeof` and
            // `instanceof` read back out.
            (g, Ty::Unknown) if crate::ty::boxable(g) => {
                self.boxed.borrow_mut().insert(g.clone());
                true
            }
            // The same box named as a member, which is what `object` is: a sum
            // of `unknown`'s non-primitive tags, so the arm above is reached
            // through `tagged_members` rather than by the type being `unknown`
            // itself. Without this a class, a `Date` and an object literal are
            // each refused as an `object`, which is most of what it admits.
            (g, Ty::Described) if crate::ty::boxable(g) => {
                self.boxed.borrow_mut().insert(g.clone());
                true
            }
            // A member of a tagged type is a value of it, and so is `undefined`
            // for an `unknown`, whose absent case is the null pointer. Nothing
            // goes the other way: which member is in the cell is not known
            // until it narrows.
            (Ty::Undef | Ty::Null, Ty::Unknown) => true,
            // A value that may be absent is one an `unknown` admits: absent is
            // the null pointer there too, and what is present has to fit.
            (Ty::Opt(inner, _), Ty::Unknown) => self.compatible(inner, want),
            // An option into a union that names both halves of it. `number |
            // null` is not a `Sum` here, being a double with a spare NaN, so
            // it reached the arm below and was asked to be one member: it is
            // two, and neither test passed. What has to hold is that each of
            // them is a member, which is the same rule a `Sum` into a wider
            // `Sum` follows one arm up. `unknown` is not here because the arm
            // above already takes it, that one being the closed set of shapes
            // rather than a union a program wrote.
            (Ty::Opt(gi, gn), Ty::Sum(_)) => {
                match self.a.tagged_members(want) {
                    Some(ms) => {
                        let has = |t: &Ty| ms.iter().any(|m| m == t);
                        (!gn.null || has(&Ty::Null))
                            && (!gn.undef || has(&Ty::Undef))
                            && ms.iter().any(|m| self.compatible(gi, m))
                    }
                    None => false,
                }
            }
            (g, Ty::Sum(_) | Ty::Unknown) => match self.a.tagged_members(want) {
                Some(ms) => ms.iter().any(|m| self.compatible(g, m)),
                None => false,
            },
            // A value with the methods a structural type names is one of it.
            // The layout is not the value's, so what crosses is a witness: an
            // object of the wanted layout whose fields are those methods bound
            // to the value. `process.stdout` reaching an
            // `interface OutputSink { write(chunk: string): void }` is the
            // shape of it, and the cost is one object and one closure per
            // method at the coercion rather than two words on every value.
            //
            // A layout of data members is not this: it stays what it is, and
            // an options bag pays nothing.
            (g, Ty::Iface(i)) if !matches!(g, Ty::Undef | Ty::Null | Ty::Never) => {
                self.same_iface(g, *i) || self.satisfies(g, *i)
            }
            // A layout that begins with another layout is one of them, the
            // way a subclass is its base: the fields it shares are at the
            // offsets the narrower type reads, so the pointer needs no work
            // and the value keeps its identity.
            //
            // Everything else structural is refused. A shape here is a fixed
            // set of offsets rather than a set of names, so a type whose
            // fields are the same in a different order is a different layout,
            // and answering it would mean copying the object and losing the
            // identity a caller can observe.
            (Ty::Shape(a), Ty::Shape(b)) => {
                let (sa, sb) = (&self.a.shapes[*a as usize], &self.a.shapes[*b as usize]);
                sa.fields.len() >= sb.fields.len()
                    && sa.fields.iter().zip(&sb.fields).all(|(x, y)| {
                        x.name == y.name && self.same_slot(&x.ty, &y.ty)
                    })
            }
            (g, Ty::Opt(w, _)) => self.compatible(g, w),
            // `never` is the bottom type: nothing ever produces a value of it,
            // so it stands in wherever a value is wanted. `Promise.reject`
            // hands back a `Promise<never>`, and that has to sit in an array
            // of `Promise<number>` the way TypeScript lets it.
            (Ty::Promise(a), Ty::Promise(b)) if **a == Ty::Never || **b == Ty::Never => true,
            (Ty::Promise(a), Ty::Promise(b)) => self.compatible(a, b),
            (Ty::Fn(a), Ty::Fn(b)) => {
                // The source's *required* parameters, not all of them: one
                // with more than the target has is assignable where the extra
                // ones are optional, which is TypeScript's own rule.
                // `Promise<void>`'s `resolve` is exactly that shape, and
                // `new Promise<void>((done) => setTimeout(done, 5))` is the
                // call that showed it: `done` takes an optional value and the
                // position wants a `() => void`.
                // A rest has no upper arity, so a callback of any width fits
                // one: `(a, b) => ...` in a `(...args: T[]) => R` slot is a
                // call node makes and `fn_adapter` is what reads the two
                // arguments back out of the packed array.
                (b.rest || a.min_args <= b.params.len())
                    // Either way round, which is what TypeScript does for a
                    // member declared as a method: `cleanup?(ctx: C<T>)` and
                    // `cleanup?(ctx: C<U>)` are one type there, and the
                    // contravariant reading would refuse every generic
                    // interface passed at another instantiation.
                    && a.params.iter().enumerate().all(|(i, x)| {
                        // Past what the position declares is a parameter the
                        // call never fills, which JavaScript leaves
                        // `undefined` and TypeScript does not check.
                        // `new Promise<void>((res) => setTimeout(res, 10))`
                        // is the shape: `res` takes an optional value and
                        // `setTimeout`'s callback declares none.
                        match crate::infer::closure::hint_param(b, i) {
                            Some(y) => self.compatible(x, &y) || self.compatible(&y, x),
                            None => true,
                        }
                    })
                    // A position asking for a `boolean` is asking whether what
                    // it gets is true, which every value answers.
                    // TypeScript's own `some`, `every`, `filter` and the
                    // `find` family declare that return as `unknown` for this
                    // reason, and `some(v => v.help)` over a
                    // `string | undefined` is what it buys. The truthiness
                    // test is the conversion at the callback's return, so what
                    // reaches the caller is still a boolean.
                    && (b.ret == Ty::Void
                        || b.ret == Ty::Bool
                        || self.compatible(&a.ret, &b.ret))
            }
            _ => false,
        }
    }

    /// Whether a value of this type has every method the layout names, in a
    /// form the position can call, and whether each is one a witness can be
    /// built for.
    ///
    /// The second question is the table's: a member the compiler lowers to a
    /// runtime call has a thunk, and one whose lowering is control flow does
    /// not. Asking it here is what makes the refusal one error at the
    /// assignment rather than a later one naming a symbol.
    /// Two instantiations of one interface, which are two layouts holding the
    /// same fields in the same order.
    ///
    /// `instantiate` reserves a layout per set of arguments rather than
    /// interning one, so `EffectIterator<A>` and `EffectIterator<B>` are two
    /// indices carrying one name. The `Shape` arm already reads that pair
    /// structurally; an interface reached the witness above it instead, and
    /// `satisfies` wants every member to be a method and answers no at the
    /// first data field. Every `Effect` carrying an `@@iterator` therefore
    /// disagreed with every other about it, which is 1,221 of Effect's field
    /// disagreements and the largest single one.
    ///
    /// The same test the layout rule makes, so what it licenses is what a
    /// slot already licenses: the fields line up by name and each pair shares
    /// a slot, and the pointer is reused rather than converted.
    fn same_iface(&self, got: &Ty, i: u32) -> bool {
        let (Ty::Shape(a) | Ty::Iface(a)) = got.inner() else { return false };
        let (Some(sa), Some(sb)) =
            (self.a.shapes.get(*a as usize), self.a.shapes.get(i as usize))
        else {
            return false;
        };
        sa.fields.len() >= sb.fields.len()
            && sa
                .fields
                .iter()
                .zip(&sb.fields)
                .all(|(x, y)| x.name == y.name && self.same_slot(&x.ty, &y.ty))
    }

    fn satisfies(&self, got: &Ty, i: u32) -> bool {
        let Some(sh) = self.a.shapes.get(i as usize) else { return false };
        sh.fields.clone().iter().all(|f| {
            let Ty::Fn(_) = f.ty.inner() else { return false };
            match self.bound_method(got, &f.name) {
                Some(sig) => self.compatible(&Ty::Fn(Box::new(sig)), f.ty.inner()),
                // A member the interface declared optional need not be there,
                // which is the whole of what `flush?(): void` says. What it
                // does not say is that something else may stand under the
                // name: a field of function type is a member a witness slot
                // cannot hold, and calling it absent put a null in the slot
                // and skipped a `?.()` the value should have taken. The same
                // member declared required is already refused here, so this
                // only makes the two agree.
                None => f.ty.is_opt() && !self.declares(got, &f.name),
            }
        })
    }

    /// The iteration member a class declares, where it is a generator this
    /// loop can drive. A member under that name that is not one is no answer:
    /// what a `for...of` needs is a state machine to step.
    ///
    /// `r#async` picks which name and which kind of generator, and the caller
    /// asks for the async one only under `for await`. A class that declares
    /// both is walked by the one the loop asked for, which is what node does.
    pub(super) fn iterator_of(&self, class: &str, r#async: bool) -> Option<&FnSig> {
        let name = if r#async { crate::infer::ASYNC_ITERATOR } else { crate::infer::ITERATOR };
        let sig = self.a.classes.get(class)?.methods.get(name)?;
        (sig.is_generator && sig.is_async == r#async && sig.params.is_empty()).then_some(sig)
    }

    /// Whether a value declares anything at all under this name, in whatever
    /// shape. A method is what a witness slot holds; anything else there is a
    /// member the witness cannot reach and must not report as absent.
    fn declares(&self, got: &Ty, name: &str) -> bool {
        match got.inner() {
            Ty::Class(c) => self.a.classes.get(c).is_some_and(|ci| {
                ci.field(name).is_some()
                    || ci.getters.contains_key(name)
                    || ci.methods.contains_key(name)
            }),
            Ty::Shape(s) => {
                self.a.shapes.get(*s as usize).is_some_and(|sh| sh.field(name).is_some())
            }
            other => crate::api::method(other, name).is_some(),
        }
    }

    /// The signature of a method on a value, where a witness can call it.
    pub(super) fn bound_method(&self, got: &Ty, name: &str) -> Option<crate::ty::FnTy> {
        // A layout already holds the method as a field, so what a witness over
        // one carries is a load and a call rather than a thunk.
        if let Ty::Shape(s) = got.inner() {
            let (_, f) = self.a.shapes.get(*s as usize)?.field(name)?;
            let Ty::Fn(sig) = &f.ty else { return None };
            return Some((**sig).clone());
        }
        // A class keeps its methods in a table of its own rather than as
        // fields, so a witness over one carries a call to the member the class
        // declared. Without this a `class Sq implements Shape` was not a
        // `Shape`, which is the ordinary way a program writes one.
        if let Ty::Class(c) = got.inner() {
            let sig = self.a.classes.get(c)?.methods.get(name)?;
            return Some(sig.as_value());
        }
        let m = crate::api::method(got.inner(), name)?;
        if !crate::api::thunkable(m) {
            return None;
        }
        Some(crate::ty::FnTy::new((m.params)(got.inner()), (m.ret)(got.inner())))
    }

    pub(super) fn check_assign(&mut self, span: Span, got: &Ty, want: &Ty) {
        if !self.compatible(got, want) {
            let (w, g) = (self.a.show(want).to_string(), self.a.show(got).to_string());
            // Two layouts can render the same and be different: an interface
            // with a type parameter is a layout per instantiation, and both
            // carry the name it was declared with. Saying which field
            // disagrees is the only part of that a reader can act on.
            if w == g
                && let Some(why) = self.first_disagreement(got, want)
            {
                self.err(span, format!("expected `{w}`, found another `{g}`: {why}"));
                return;
            }
            self.err(span, format!("expected `{w}`, found `{g}`"));
        }
    }

    /// Whether a value of `got` can sit in a slot declared `want` with the
    /// pointer reused rather than converted.
    ///
    /// Assignable is not enough. The rule above hands the same pointer to a
    /// reader that will release the slot the way its own declaration says, so
    /// the two have to be released the same way. `Record<string, ArgDef>` and
    /// a layout of the same names are assignable in both directions and are a
    /// hash table and a run of fields at run time: a slot declared as the one
    /// and holding the other called `ts_map_drop` on an object that was never
    /// a map, and the count of a record it freed went negative three
    /// statements later.
    fn same_slot(&self, got: &Ty, want: &Ty) -> bool {
        if got == want {
            return true;
        }
        let (g, w) = (got.inner(), want.inner());
        if g == w {
            return got.is_opt() == want.is_opt() || (g.is_ptr() && w.is_ptr());
        }
        // `never` shares every slot, because nothing is ever in one. The
        // release a slot performs is on the value it holds, and a field typed
        // as the bottom holds none that a program produced: `Eff<never>` into
        // `Eff<A>` is what `Promise<never>` into `Promise<number>` already is
        // one arm down, where the pair falls through to `counting_ops` and
        // agrees. Only this direction; a value in a slot declared `never` is
        // refused by assignability before it reaches here.
        if *g == Ty::Never {
            return true;
        }
        match (g, w) {
            // A derived class in a base's slot is released through the vtable,
            // which is what that indirection is for.
            (Ty::Class(a), Ty::Class(b)) => {
                Self::derives_from(&self.a, a, b) || Self::derives_from(&self.a, b, a)
            }
            // A layout the compiler wrote is released field by field, so what
            // one slot may hold is what walks the same fields. Two indices are
            // not two layouts: `instantiate` reserves a layout rather than
            // interning one, so two sets of arguments that produce the same
            // fields produce two of them, and `interface X extends decodeTo<A,
            // B> { readonly "Rebuild": X }` is that shape seventy-one times in
            // Effect's `Schema.ts`.
            (Ty::Shape(a) | Ty::Iface(a), Ty::Shape(b) | Ty::Iface(b)) => {
                self.same_layout(*a, *b, &mut Vec::new())
            }
            (Ty::Shape(_) | Ty::Iface(_) | Ty::Union(_) | Ty::Sum(_) | Ty::Tuple(_) | Ty::Unknown, _)
            | (_, Ty::Shape(_) | Ty::Iface(_) | Ty::Union(_) | Ty::Sum(_) | Ty::Tuple(_) | Ty::Unknown) => {
                false
            }
            // The rest the runtime counts, and which release a value needs is
            // decided by its own type rather than by what it holds.
            _ => crate::rc::counting_ops(g) == crate::rc::counting_ops(w),
        }
    }

    /// Whether two layouts hold the same things in the same places, so a value
    /// of one is released correctly through a slot typed as the other.
    ///
    /// Coinductive, because each of them may hold itself: the pair is assumed
    /// equal while the walk is deciding it, which is the assumption
    /// assignability already makes for a layout that holds itself. Without it
    /// `X` whose `Rebuild` is `X` against a base whose `Rebuild` is the base
    /// does not terminate.
    ///
    /// The names and the order are part of it, the fields being sorted into
    /// one canonical order before a layout is interned, so equal lists mean
    /// equal offsets and the same release either way round.
    fn same_layout(&self, a: u32, b: u32, seen: &mut Vec<(u32, u32)>) -> bool {
        if a == b {
            return true;
        }
        let pair = if a < b { (a, b) } else { (b, a) };
        if seen.contains(&pair) {
            return true;
        }
        let (Some(sa), Some(sb)) =
            (self.a.shapes.get(a as usize), self.a.shapes.get(b as usize))
        else {
            return false;
        };
        if sa.fields.len() != sb.fields.len() || sa.iface != sb.iface {
            return false;
        }
        let pairs: Vec<(Field, Field)> =
            sa.fields.iter().cloned().zip(sb.fields.iter().cloned()).collect();
        seen.push(pair);
        let same = pairs.iter().all(|(x, y)| {
            x.name == y.name
                && x.repr == y.repr
                && match (x.ty.inner(), y.ty.inner()) {
                    (Ty::Shape(i) | Ty::Iface(i), Ty::Shape(j) | Ty::Iface(j)) => {
                        x.ty.is_opt() == y.ty.is_opt() && self.same_layout(*i, *j, seen)
                    }
                    _ => self.same_slot(&x.ty, &y.ty),
                }
        });
        seen.pop();
        same
    }

    /// The path to the first thing two types disagree about, rendered.
    ///
    /// Two layouts can render the same and be different, an interface with a
    /// type parameter being a layout per instantiation, and the disagreement
    /// is often several fields down. Naming the path is the only part of that
    /// a reader can act on.
    /// Whether a type argument satisfies a type parameter's bound.
    ///
    /// Not `compatible`, and the difference is the whole reason this exists: a
    /// constraint's body is monomorphised on the type that arrives, so the
    /// bound asks for a *shape* and never for a slot the pointer can be reused
    /// in. `string` satisfies `{ length: number }` and no `string` may sit in
    /// a slot declared that way; `("a" | "b")[]` satisfies `string[]` and
    /// assigning one would let a `string` be written into it.
    ///
    /// Deliberately three rules and not a second type checker. Each is a
    /// probe in `tests/types/`: `unknown` asks for nothing, an array's
    /// bound is its element's, and a structural bound is the members the
    /// receiver has, wherever those come from. A receiver whose members are
    /// the table's answers from the table, which is what makes `len("abc")`
    /// work without `string` having a layout at all.
    pub(super) fn satisfies_bound(&mut self, got: &Ty, want: &Ty, d: u32) -> bool {
        // Deep enough is an answer of yes: a bound that recurses further than
        // this is one nothing in the tree writes, and a false rejection is
        // worse than a check that stops.
        if d > 6 || self.compatible(got, want) {
            return true;
        }
        match (got.inner(), want.inner()) {
            // `unknown` and the table's `_` ask for nothing. `Boxed<any>` is
            // what reaches here, `any` being an `unknown` said honestly.
            (_, Ty::Unknown | Ty::Void) => true,
            // An array's bound is its element's, which is TypeScript's own
            // rule for one and is unsound for a slot and not for a bound.
            (Ty::Array(g), Ty::Array(w)) => self.satisfies_bound(g, w, d + 1),
            // A stream is an async iterable, which is what `for await` over
            // one already is: it goes through the lowering written for an
            // async generator, unchanged, because from the loop's side the two
            // are the same pair. Assignable it is not, and must not be: a slot
            // declared `AsyncIterable<T>` holding a `Readable` would be
            // released through a generator's destructor. A bound has no slot.
            (
                Ty::Readable(g)
                | Ty::ReadableStream(g)
                | Ty::Gen(g)
                | Ty::AsyncGen(g),
                Ty::AsyncGen(w),
            ) => self.satisfies_bound(g, w, d + 1),
            (_, Ty::Shape(wi) | Ty::Iface(wi)) => {
                let Some(sh) = self.a.shapes.get(*wi as usize).cloned() else { return false };
                sh.fields.iter().all(|f| match self.member_for_bound(got, &f.name) {
                    Some(t) => self.satisfies_bound(&t, &f.ty, d + 1),
                    None => f.ty.is_opt(),
                })
            }
            _ => false,
        }
    }

    /// The type of one member of a receiver, for a structural bound.
    ///
    /// The same walk a property read makes, which is what makes `string`
    /// satisfy `{ length: number }`: `length` is an arm in `tc_member_of` and
    /// not a row in the table, and a second copy of that rule here is the one
    /// thing this must not be. Quietly, because a bound asking for a member
    /// the receiver has not got is an answer of no rather than an error the
    /// caller wrote.
    fn member_for_bound(&mut self, got: &Ty, name: &str) -> Option<Ty> {
        let quiet = std::mem::replace(&mut self.quiet, true);
        let t = self.tc_member_of(got.clone(), name, Span::default());
        self.quiet = quiet;
        (t != Ty::Error && t != Ty::Void).then_some(t)
    }

    fn first_disagreement(&self, got: &Ty, want: &Ty) -> Option<String> {
        let mut path = Vec::new();
        let reason = self.why_not(got, want, &mut path, 0)?;
        if path.is_empty() {
            return Some(reason);
        }
        Some(format!("{} {reason}", path.join("")))
    }

    fn why_not(
        &self,
        got: &Ty,
        want: &Ty,
        path: &mut Vec<String>,
        d: u32,
    ) -> Option<String> {
        if d > 6 {
            return None;
        }
        let plain = |me: &Self| {
            let (a, b) = (me.a.show(got), me.a.show(want));
            format!("is a `{a}` where a `{b}` is wanted")
        };
        match (got.inner(), want.inner()) {
            (Ty::Shape(gi), Ty::Shape(wi)) => {
                let gf = self.a.shapes.get(*gi as usize)?.fields.clone();
                let wf = self.a.shapes.get(*wi as usize)?.fields.clone();
                for f in &wf {
                    match gf.iter().find(|h| h.name == f.name) {
                        Some(h) if !self.compatible(&h.ty, &f.ty) => {
                            path.push(format!(".{}", f.name));
                            return Some(
                                self.why_not(&h.ty, &f.ty, path, d + 1)
                                    .unwrap_or_else(|| {
                                        let (a, b) =
                                            (self.a.show(&h.ty), self.a.show(&f.ty));
                                        format!("is a `{a}` where a `{b}` is wanted")
                                    }),
                            );
                        }
                        None if !f.ty.is_opt() => {
                            path.push(format!(".{}", f.name));
                            return Some("is missing".to_string());
                        }
                        _ => {}
                    }
                }
                for h in &gf {
                    if !wf.iter().any(|f| f.name == h.name) {
                        path.push(format!(".{}", h.name));
                        return Some("is not a property there".to_string());
                    }
                }
                None
            }
            (Ty::Fn(a), Ty::Fn(b)) => {
                for (i, (x, y)) in a.params.iter().zip(&b.params).enumerate() {
                    if !self.compatible(x, y) && !self.compatible(y, x) {
                        path.push(format!("'s argument {}", i + 1));
                        return Some(
                            self.why_not(x, y, path, d + 1).unwrap_or_else(|| {
                                let (p, q) = (self.a.show(x), self.a.show(y));
                                format!("is a `{p}` where a `{q}` is wanted")
                            }),
                        );
                    }
                }
                if !self.compatible(&a.ret, &b.ret) {
                    path.push("'s result".to_string());
                    return Some(self.why_not(&a.ret, &b.ret, path, d + 1).unwrap_or_else(
                        || {
                            let (p, q) = (self.a.show(&a.ret), self.a.show(&b.ret));
                            format!("is a `{p}` where a `{q}` is wanted")
                        },
                    ));
                }
                None
            }
            _ if !self.compatible(got, want) => Some(plain(self)),
            _ => None,
        }
    }

    /// A type an exception can carry, which a `catch` binding sees as an
    /// `unknown`.
    ///
    /// Recorded the way a widening is, because it becomes the same box: the
    /// difference is only where it is built. `ts_current_exc_unknown` reads the
    /// id out of the value's counting operations, and a type nobody recorded
    /// has none, so the box would carry -1 and `typeof` would answer for a
    /// type this program never named.
    fn throwable(&mut self, ty: &Ty) {
        let t = ty.inner();
        if crate::ty::boxable(t) {
            self.boxed.borrow_mut().insert(t.clone());
        }
    }

    /// Whether `using` can take a value of this type.
    ///
    /// A class that declares `[Symbol.dispose]()`, or one of the two values the
    /// specification lets through and disposes nothing of. An option of either
    /// is both: the absent case is the second and the present case the first,
    /// which is what `using r = maybeOpen()` is.
    pub(super) fn disposable(&self, ty: &Ty) -> bool {
        match ty.inner() {
            Ty::Null | Ty::Undef | Ty::Error | Ty::Never => true,
            Ty::Class(c) => self
                .a
                .classes
                .get(c)
                .is_some_and(|ci| ci.methods.contains_key(crate::infer::DISPOSE)),
            _ => false,
        }
    }

    pub(super) fn tc_stmt(&mut self, stmt: &'a Statement<'a>) {
        match stmt {
            Statement::VariableDeclaration(decl) => self.tc_var_decl(decl),
            Statement::ExpressionStatement(e) => {
                self.tc_expr(&e.expression, None);
                // `assertIsString(v)`, whose annotation says what holds if it
                // returns at all. It narrows from here to the end of the
                // block rather than on a branch, which is the difference
                // between `asserts v is T` and `v is T`, so the undo is
                // dropped rather than run.
                if let Expression::CallExpression(c) = &e.expression {
                    let _ = self.narrow_assertion(c);
                }
            }
            Statement::ReturnStatement(r) => {
                let want = self.cur_ret();
                match (&r.argument, want) {
                    (None, Ty::Void) => {}
                    // A declared return that admits the absence is one a bare
                    // `return` answers: `void | Promise<void>` is what a
                    // handler is declared with and returning nothing is how
                    // it leaves early.
                    (None, ref t) if voidable_ret(t) => {}
                    (None, t) => self.err(r.span, format!("expected a `{}` return value", self.a.show(&t))),
                    (Some(e), Ty::Void) => {
                        self.tc_expr(e, None);
                        if self.yield_ty.is_some() {
                            self.err(
                                r.span,
                                "a generator's `return` value needs the second type parameter of `Generator`, which nothing here carries",
                            );
                        } else {
                            self.err(r.span, "this function returns void");
                        }
                    }
                    (Some(e), t) => {
                        let got = self.tc_expr(e, Some(&t));
                        // `return somePromise` inside an `async` function is
                        // an implicit await everywhere else. Here the body
                        // returns the value and the caller is handed the
                        // promise, so the two do not meet and the fix is to
                        // say so rather than to leave the reader with a type
                        // mismatch that reads like a mistake.
                        if self.in_async && matches!(got.inner(), Ty::Promise(inner) if **inner == t) {
                            self.err(
                                r.span,
                                format!("an `async` function here returns a `{}` rather than a promise of one; write `return await ...`", self.a.show(&t)),
                            );
                        } else if !(self.ret_hinted && t == Ty::Bool) {
                            self.check(e.span(), &got, &t);
                        }
                    }
                }
            }
            Statement::BlockStatement(b) => self.tc_seq(&b.body),
            Statement::IfStatement(s) => {
                // An arm a runtime check cannot reach is not checked, because
                // the loader did not read what it imports. The two ask the one
                // function so they cannot disagree: a branch elided there and
                // checked here would be typed against a module that was never
                // loaded, which is the error this used to report.
                if let Some(live) = crate::loader::fold_bool(&s.test) {
                    // The test itself is not checked. What it names are this
                    // compiler's own constants rather than the program's
                    // values, and `globalThis` is not a value here at all, so
                    // checking it would report the very expression the fold
                    // just answered.
                    if live {
                        self.tc_stmt(&s.consequent);
                    } else if let Some(a) = &s.alternate {
                        self.tc_stmt(a);
                    }
                    return;
                }
                self.tc_cond(&s.test);
                let before = self.narrowed.clone();

                let saved = self.narrow(&s.test, true);
                self.tc_stmt(&s.consequent);
                let after_then = std::mem::replace(&mut self.narrowed, before.clone());
                let then_exits = stmt_exits(&s.consequent);
                drop(saved);

                let saved = self.narrow(&s.test, false);
                let mut else_exits = false;
                if let Some(a) = &s.alternate {
                    self.tc_stmt(a);
                    else_exits = stmt_exits(a);
                }
                let after_else = std::mem::replace(&mut self.narrowed, before.clone());
                drop(saved);

                // What a path holds past the `if` is what the branch that ran
                // left it as. Where both can run and they disagree, nothing is
                // known that was not known before, and a branch that cannot
                // fall through says nothing about what follows: that last case
                // is what makes `if (x === undefined) return;` narrow the rest
                // of the function.
                self.narrowed =
                    join_branches(&before, after_then, then_exits, after_else, else_exits);
            }
            Statement::WhileStatement(s) => {
                self.tc_cond(&s.test);
                let saved = self.narrow(&s.test, true);
                self.tc_maybe(|me| me.tc_stmt(&s.body));
                self.unnarrow(saved);
            }
            Statement::DoWhileStatement(s) => {
                self.tc_maybe(|me| me.tc_stmt(&s.body));
                self.tc_cond(&s.test);
            }
            Statement::ForStatement(s) => {
                match &s.init {
                    Some(ForStatementInit::VariableDeclaration(d)) => self.tc_var_decl(d),
                    Some(other) => {
                        if let Some(e) = other.as_expression() {
                            self.tc_expr(e, None);
                        }
                    }
                    None => {}
                }
                if let Some(t) = &s.test {
                    self.tc_cond(t);
                }
                self.tc_maybe(|me| {
                    me.tc_stmt(&s.body);
                    if let Some(u) = &s.update {
                        me.tc_expr(u, None);
                    }
                });
            }
            Statement::ForOfStatement(s) => {
                // `for (using x of xs)` disposes at the end of every turn, and
                // the loop binds its variable directly rather than through a
                // scope this builder opens. Accepting it would compile the
                // binding and drop the disposal, which is the failure the
                // refusal exists to stop; the same loop with the declaration
                // moved into the body is built.
                if let ForStatementLeft::VariableDeclaration(d) = &s.left
                    && matches!(
                        d.kind,
                        VariableDeclarationKind::Using | VariableDeclarationKind::AwaitUsing
                    ) {
                        self.err(
                            d.span,
                            "`using` in a `for...of` head is not built: the turn is where the \
                             disposal belongs and the loop binds its name outside one. Write \
                             `for (const x of xs) { using held = x; ... }`, which is the same \
                             scope said out loud",
                        );
                    }
                let arr = self.tc_expr(&s.right, None);
                // Iterating one of these walks a null pointer, and the match
                // below reads through `inner()`, so without this a nullable
                // array is iterated as an array and the program dies at the
                // first element.
                if arr.nullish().is_some() {
                    self.err(
                        s.right.span(),
                        format!("`{}` may be null; use `!` or narrow it before iterating", self.a.show(&arr)),
                    );
                }
                let elem = match arr.inner() {
                    Ty::Array(e) | Ty::Iter(e) | Ty::Set(e) | Ty::Gen(e) => (**e).clone(),
                    // A typed array's element is a `number` whatever its
                    // width: the width is storage, and the load widens it.
                    Ty::TypedArray(p) => p.elem_ty(),
                    // An async generator hands over one promise per step, so
                    // it is reachable only through `for await`. Without the
                    // `await` the binding would be the step rather than the
                    // value, which is a wrong answer rather than a missing
                    // feature, so it is named here.
                    // A stream steps the same way and for the same reason:
                    // the next chunk is a promise, so the loop has to await it.
                    Ty::AsyncGen(e) | Ty::ReadableStream(e) => {
                        if !s.r#await {
                            self.err(
                                s.right.span(),
                                format!("`for await...of` is what walks an `{arr}`; a plain `for...of` cannot"),
                            );
                        }
                        (**e).clone()
                    }
                    // A readline interface, whose steps are lines and which
                    // waits for each the same way.
                    Ty::Readline => {
                        if !s.r#await {
                            self.err(
                                s.right.span(),
                                format!("`for await...of` is what walks an `{arr}`; a plain `for...of` cannot"),
                            );
                        }
                        Ty::Str
                    }
                    // Node's own `Readable`, whose steps are its chunks and
                    // which waits for each the same way the web one does.
                    Ty::Readable(e) => {
                        if !s.r#await {
                            self.err(
                                s.right.span(),
                                format!("`for await...of` is what walks a `{arr}`; a plain `for...of` cannot"),
                            );
                        }
                        (**e).clone()
                    }
                    // A directory, whose steps are its entries. `opendir`
                    // exists to be read with this loop, and node's own
                    // documentation opens with it.
                    Ty::Dir => {
                        if !s.r#await {
                            self.err(
                                s.right.span(),
                                format!("`for await...of` is what walks a `{arr}`; a plain `for...of` cannot"),
                            );
                        }
                        Ty::Dirent
                    }
                    Ty::Str => Ty::Str,
                    // A tuple, whose length is fixed and whose positions may
                    // differ. `for...of` binds one type, so this walks the one
                    // whose positions agree: `["long", "short"] as const` is a
                    // tuple of two strings and a loop over it is a loop over
                    // strings. Where they do not agree the loop is refused
                    // naming the two, which is what TypeScript's own union
                    // would have made unusable anyway.
                    Ty::Tuple(items) => {
                        let items = items.clone();
                        self.tuple_walk(&items, s.right.span(), "`for...of`")
                    }
                    // A class of the program's own, iterable because it wrote
                    // `[Symbol.iterator]`. What that member hands over is what
                    // the loop binds, and the loop drives the generator it
                    // answers with exactly as it drives one written as a
                    // `function*`.
                    // `for await` reads `[Symbol.asyncIterator]` where the
                    // class has one and falls back to the sync member
                    // otherwise, awaiting each value it hands over, which is
                    // what node does with a sync iterable in that loop.
                    Ty::Class(c) => {
                        let a = s.r#await.then(|| self.iterator_of(c, true)).flatten();
                        match a.or_else(|| self.iterator_of(c, false)) {
                            Some(sig) => sig.yields.clone(),
                            None => {
                                let ci = self.a.classes.get(c);
                                let has = |n: &str| {
                                    ci.is_some_and(|ci| ci.methods.contains_key(n))
                                };
                                let why = if !s.r#await
                                    && has(crate::infer::ASYNC_ITERATOR)
                                    && !has(crate::infer::ITERATOR)
                                {
                                    "whose only iteration member is \
                                     `[Symbol.asyncIterator]`, which `for await...of` walks \
                                     and a plain `for...of` cannot"
                                } else if has(crate::infer::ITERATOR)
                                    || has(crate::infer::ASYNC_ITERATOR)
                                {
                                    "whose iteration member is not a generator of no \
                                     arguments, which is the only shape this walks"
                                } else {
                                    "which has no `[Symbol.iterator]`"
                                };
                                self.err(
                                    s.right.span(),
                                    format!("`for...of` cannot walk a `{c}`, {why}"),
                                );
                                Ty::Error
                            }
                        }
                    }
                    // A statement being walked, which `iterate` answers: the
                    // row it steps to, built where the loop consumes it.
                    Ty::RowIter(row) => (**row).clone(),
                    Ty::Map(k, v) => Ty::Tuple(vec![(**k).clone(), (**v).clone()]),
                    // The same pairs a `Map` walks, and for the same reason:
                    // a query is a list of name and value.
                    Ty::SearchParams => Ty::Tuple(vec![Ty::Str, Ty::Str]),
                    // Segments walk as the records they hold. Which record it
                    // is came from the granularity written at the call, which
                    // is why the type carries it.
                    Ty::Segments(word) => {
                        let name = if *word { "WordSegment" } else { "Segment" };
                        // Interned here rather than looked up: a program that
                        // only walks its segments never reaches `containing`,
                        // so nothing else would have made the shape and the
                        // builder would find none.
                        match crate::api::record::find(name) {
                            Some(rec) => Ty::Shape(self.intern_shape((rec.fields)())),
                            None => Ty::Error,
                        }
                    }
                    other => {
                        self.err(
                            s.right.span(),
                            format!("`for...of` needs an array, typed array, generator, iterator, set or string, got `{}`", self.a.show(other)),
                        );
                        Ty::Error
                    }
                };
                // `for await (const v of xs)` waits on each element, so the
                // binding is what the element resolves to rather than the
                // promise itself.
                let elem = if s.r#await {
                    // A module's top level suspends the same way an async
                    // body does, which is what makes top-level `await` work;
                    // this asked only about a function and so refused the loop
                    // form of the same thing.
                    if !self.in_async && self.cur_fn.is_some() {
                        self.err(s.span, "`for await` outside an async function");
                    }
                    match elem.inner() {
                        Ty::Promise(t) => (**t).clone(),
                        other => other.clone(),
                    }
                } else {
                    elem
                };
                if let ForStatementLeft::VariableDeclaration(d) = &s.left {
                    let mutable = d.kind != VariableDeclarationKind::Const;
                    self.bind_pattern(&d.declarations[0].id, elem, mutable);
                } else {
                    self.err(s.span, "`for...of` needs a `const`/`let` binding");
                }
                self.tc_maybe(|me| me.tc_stmt(&s.body));
            }
            // `for...in` enumerates property names, which for a layout are
            // the ones it declares and for an array are its indices written
            // out as strings. A `Map` keeps its entries somewhere that is not
            // a property, so enumerating one yields nothing at all, and a
            // program that wrote it meant `keys()`.
            Statement::ForInStatement(s) => {
                let obj = self.tc_expr(&s.right, None);
                match obj.inner() {
                    Ty::Shape(_) | Ty::Class(_) | Ty::Array(_) | Ty::Dict(_) => {}
                    Ty::Map(..) | Ty::Set(_) => self.err(
                        s.right.span(),
                        format!("`for...in` enumerates properties, and `{}` keeps its entries elsewhere; iterate `keys()`", obj.inner()),
                    ),
                    other => self.err(
                        s.right.span(),
                        format!("`for...in` needs an object or an array, got `{}`", self.a.show(other)),
                    ),
                }
                if let ForStatementLeft::VariableDeclaration(d) = &s.left {
                    let mutable = d.kind != VariableDeclarationKind::Const;
                    self.bind_pattern(&d.declarations[0].id, Ty::Str, mutable);
                } else {
                    self.err(s.span, "`for...in` needs a `const`/`let` binding");
                }
                self.tc_maybe(|me| me.tc_stmt(&s.body));
            }
            Statement::ThrowStatement(t) => {
                let ty = self.tc_expr(&t.argument, None);
                if !ty.is_ptr() && ty != Ty::Error {
                    let shown = self.a.show(&ty).to_string();
                    self.err(t.span, format!("cannot throw a `{shown}`; throw an object"));
                }
                // A catch binding is an `unknown`, and this is a value that can
                // reach one. It is not a widening: what travels is the value
                // and its counting operations, and the tag is built where it is
                // caught. What the box needs from here is that the type is in
                // the program's set of described ones, so it has an id.
                self.throwable(&ty);
            }
            Statement::TryStatement(t) => {
                // A `try` may stop anywhere in it, so what it assigned is not
                // what holds after; the same for a handler, which may not run
                // at all.
                self.tc_maybe(|me| me.tc_seq(&t.block.body));
                if let Some(f) = &t.finalizer {
                    self.tc_seq(&f.body);
                }
                if let Some(h) = &t.handler {
                    if let Some(param) = &h.param {
                        let BindingPattern::BindingIdentifier(id) = &param.pattern else {
                            self.err(h.span, "destructuring a catch parameter is not supported");
                            return;
                        };
                        // `unknown`, which is what `tsc --strict` types it as
                        // and the only thing that is true: what arrives is
                        // whatever was thrown. It used to be `Error` whatever
                        // that was, so `throw "a string"` could not be observed
                        // as a string at all, and `typeof e === "string"` was a
                        // test the program could write and never pass.
                        //
                        // An annotation is still taken, `catch (e: E)` being a
                        // program saying it knows what reaches here. `tsc`
                        // allows only `any` and `unknown` there.
                        let ty = match &param.type_annotation {
                            Some(a) => self.resolve(&a.type_annotation),
                            None => {
                                // Every error class the program has, whether or
                                // not a `throw` in it names one. The runtime
                                // raises its own `Error`, and `Promise.any`
                                // rejects with an `AggregateError` the promise
                                // lowering builds: neither is a `throw` the
                                // checker walks, and a class with no id boxes
                                // as -1, which `instanceof` then answers false
                                // for.
                                let errs: Vec<String> = self
                                    .a
                                    .classes
                                    .keys()
                                    .filter(|c| Self::derives_from(&self.a, c, "Error"))
                                    .cloned()
                                    .collect();
                                for c in errs {
                                    self.throwable(&Ty::Class(c));
                                }
                                Ty::Unknown
                            }
                        };
                        if let Some(sym) = self.binding_sym(id) {
                            self.set_var_ty(sym, ty);
                            self.a.var_mut.insert(sym, false);
                        }
                    }
                    self.tc_maybe(|me| me.tc_seq(&h.body.body));
                }
            }
            Statement::SwitchStatement(s) => {
                let d = self.tc_expr(&s.discriminant, None);
                // A switch over a set of string literals that names every one
                // of them needs no `default`: there is no value left for one
                // to catch. TypeScript reads it the same way, which is what
                // lets a function whose every arm returns end at the switch.
                if !d.is_opt() {
                    let members: Vec<String> = match d.inner() {
                        Ty::StrSet(ms) => ms.clone(),
                        Ty::StrLit(l) => vec![l.clone()],
                        _ => Vec::new(),
                    };
                    let covered: Vec<String> = s
                        .cases
                        .iter()
                        .filter_map(|c| match c.test.as_ref() {
                            Some(Expression::StringLiteral(l)) => Some(l.value.to_string()),
                            _ => None,
                        })
                        .collect();
                    if !members.is_empty() && members.iter().all(|m| covered.contains(m)) {
                        self.exhaustive.insert((self.file, s.span.start));
                    }
                }
                // Every literal an arm names, which is what a `default`
                // rules out: the arm that runs is the one no other matched.
                let named: Vec<String> = s
                    .cases
                    .iter()
                    .filter_map(|c| match c.test.as_ref() {
                        Some(Expression::StringLiteral(l)) => Some(l.value.to_string()),
                        _ => None,
                    })
                    .collect();
                for case in &s.cases {
                    if let Some(t) = &case.test {
                        let got = self.tc_expr(t, Some(&d));
                        if !self.compatible(&got, &d) && !self.compatible(&d, &got) {
                            let (g, dd) = (self.a.show(&got), self.a.show(&d));
                            self.err(t.span(), format!("cannot compare `{}` with `{}`", g, dd));
                        }
                    }
                    // An arm narrows what the switch is on, exactly as the
                    // chain of `===` it stands for would: the arm keeps the
                    // member its literal names and the `default` keeps the
                    // ones no arm did.
                    let undo = match case.test.as_ref() {
                        Some(Expression::StringLiteral(l)) => {
                            let lit = [l.value.to_string()];
                            self.narrow_case(&s.discriminant, &lit, true)
                        }
                        Some(_) => Vec::new(),
                        None => self.narrow_case(&s.discriminant, &named, false),
                    };
                    // One arm of several, so what it assigned is not what
                    // holds after the switch.
                    self.tc_maybe(|me| {
                        for st in &case.consequent {
                            me.tc_stmt(st);
                        }
                    });
                    self.unnarrow(undo);
                }
            }
            Statement::LabeledStatement(l) => self.tc_stmt(&l.body),
            // A namespace holding only types is the declaration syntax that
            // predates ES modules, and it contributes what an `interface`
            // beside it does: `declare_types` has already registered its
            // members under the name each is reachable by. One that is not
            // `declare` has statements that run and is not this.
            Statement::TSNamespaceDeclaration(m) if m.declare || self.graph.unit(self.file).declaration => {}
            Statement::TSGlobalDeclaration(g) if g.declare || self.graph.unit(self.file).declaration => {}
            // `declare module "./lib.ts" { interface X { ... } }`, which
            // `apply_augmentations` performed and which runs nothing: the
            // members are types and the merge happened before any body was
            // typed. The half that declares a value is refused where it is
            // declared, by `refuse_augmentations`.
            Statement::TSExternalModuleDeclaration(_) => {}
            Statement::BreakStatement(_)
            | Statement::ContinueStatement(_)
            | Statement::EmptyStatement(_)
            | Statement::TSTypeAliasDeclaration(_)
            | Statement::TSInterfaceDeclaration(_)
            | Statement::TSEnumDeclaration(_)
            | Statement::ImportDeclaration(_)
            | Statement::ExportNamedDeclaration(_)
            | Statement::ExportFromDeclaration(_)
            | Statement::ExportAllDeclaration(_)
            | Statement::ExportDefaultDeclaration(_) => {}
            Statement::FunctionDeclaration(f) => {
                self.err(f.span, "nested functions need closure conversion; declare it at top level")
            }
            other => self.err(other.span(), "this statement is outside the supported subset"),
        }
    }

    fn cur_ret(&self) -> Ty {
        match &self.cur_fn {
            None | Some(FnKey::Ctor(_)) => Ty::Void,
            Some(FnKey::Free(n)) => self.a.fns.get(n).map(|f| f.ret.clone()).unwrap_or(Ty::Void),
            Some(FnKey::Method(c, m)) => {
                let ci = self.a.classes.get(c);
                if let Some(p) = m.strip_prefix("$acc.") {
                    return ci
                        .and_then(|ci| ci.getters.get(p))
                        .map(|s| s.ret.clone())
                        .unwrap_or(Ty::Void);
                }
                ci.and_then(|c| c.methods.get(m))
                    .map(|s| s.ret.clone())
                    .unwrap_or(Ty::Void)
            }
            Some(FnKey::Lambda(n)) => {
                self.lam(*n).map(|l| l.ret.clone()).unwrap_or(Ty::Void)
            }
        }
    }

    pub(super) fn tc_cond(&mut self, e: &'a Expression<'a>) {
        let t = self.tc_expr(e, None);
        if !(matches!(t, Ty::Bool | Ty::Num | Ty::Str) || t.is_opt() || t.is_ptr())
            && t != Ty::Error
        {
            let shown = self.a.show(&t).to_string();
            self.err(e.span(), format!("`{shown}` is not usable as a condition"));
        }
    }

    /// Binds every name a pattern introduces. Array elements are
    /// `T | undefined` because an array may be shorter than the pattern, which
    /// is what `tsc --noUncheckedIndexedAccess` says too.
    fn bind_pattern(&mut self, pat: &'a BindingPattern<'a>, ty: Ty, mutable: bool) {
        match pat {
            BindingPattern::BindingIdentifier(id) => {
                if let Some(s) = self.binding_sym(id) {
                    self.set_var_ty(s, ty);
                    self.a.var_mut.insert(s, mutable);
                }
            }
            BindingPattern::AssignmentPattern(ap) => {
                // A default removes `undefined` from what the binding can be.
                let inner = match ty.nullish() {
                    Some(n) if n.undef => {
                        let rest = Nullish { null: n.null, undef: false };
                        if rest.null {
                            ty.inner().clone().opt_with(rest)
                        } else {
                            ty.inner().clone()
                        }
                    }
                    _ => ty,
                };
                let got = self.tc_expr(&ap.right, Some(&inner));
                self.check_assign(ap.right.span(), &got, &inner);
                self.bind_pattern(&ap.left, inner, mutable);
            }
            BindingPattern::ObjectPattern(op) => {
                if op.rest.is_some() {
                    self.err(op.span, "rest properties are not supported");
                }
                for prop in &op.properties {
                    if prop.computed {
                        self.err(prop.span, "computed keys are not supported here");
                        continue;
                    }
                    let Some(name) = prop_name(&prop.key) else { continue };
                    let ft = self.tc_member_of(ty.clone(), &name, prop.span);
                    self.bind_pattern(&prop.value, ft, mutable);
                }
            }
            BindingPattern::ArrayPattern(ap) => {
                // `const [a, ...r] = xs` binds `r` to the rest as an array,
                // which is `xs.slice(n)`. A tuple source would give each of
                // the remaining elements its own type and there is nowhere to
                // put them, so that one is named rather than approximated.
                if let Some(rest) = &ap.rest {
                    match ty.inner() {
                        Ty::Array(e) => {
                            let t = Ty::Array(e.clone());
                            self.bind_pattern(&rest.argument, t, mutable);
                        }
                        // `const [head, ...tail] = t` over a tuple: the rest
                        // is the elements it did not name, which is a tuple of
                        // its own and has somewhere to put each type. The
                        // length is known, so this is a fixed set of reads and
                        // not a slice.
                        Ty::Tuple(items) => {
                            let at = ap.elements.len().min(items.len());
                            let t = Ty::Tuple(items[at..].to_vec());
                            self.bind_pattern(&rest.argument, t, mutable);
                        }
                        other => self.err(
                            rest.span,
                            format!("a rest element of `{}` is not supported", self.a.show(other)),
                        ),
                    }
                }
                if let Ty::Tuple(ts) = ty.inner() {
                    let ts = ts.clone();
                    for (i, el) in ap.elements.iter().enumerate() {
                        let Some(el) = el else { continue };
                        let t = ts.get(i).cloned().unwrap_or(Ty::Undef);
                        self.bind_pattern(el, t, mutable);
                    }
                    return;
                }
                let elem = match ty.inner() {
                    Ty::Array(e) => (**e).clone().opt(),
                    other => {
                        self.err(ap.span, format!("cannot destructure a `{}` as an array", self.a.show(other)));
                        Ty::Error
                    }
                };
                for el in ap.elements.iter().flatten() {
                    self.bind_pattern(el, elem.clone(), mutable);
                }
            }
        }
    }

    /// Types an initializer with its own binding marked, so that a closure
    /// written inside it captures the name by cell rather than by value.
    fn init_scope<T>(
        &mut self,
        id: &'a oxc_ast::ast::BindingIdentifier<'a>,
        f: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let pushed = self.binding_sym(id);
        if let Some(s) = pushed {
            self.initializing.push(s);
        }
        let out = f(self);
        if pushed.is_some() {
            self.initializing.pop();
        }
        out
    }

    /// Records a binding's type before its initializer is typed, so that a
    /// callback written inside that initializer can name it.
    ///
    /// Only the type: everything else about the declaration, the mutability
    /// and the pattern binding, is decided after as it was, and the same
    /// `set_var_ty` runs again there with the same answer.
    fn pre_bind(
        &mut self,
        id: &'a oxc_ast::ast::BindingIdentifier<'a>,
        ty: &Ty,
        kind: VariableDeclarationKind,
    ) {
        if *ty == Ty::Void {
            return;
        }
        if let Some(s) = self.binding_sym(id) {
            self.set_var_ty(s, ty.clone());
            self.a.var_mut.insert(s, kind != VariableDeclarationKind::Const);
        }
    }

    /// What a call answers, where that is decided by the table rather than by
    /// the arguments.
    ///
    /// A member with a `from` rule reads its arguments, so its answer is not
    /// known until they are typed and this says nothing about it. Everything
    /// else declares its result on the line, and a module function has no
    /// receiver for that result to depend on, so reading it costs nothing and
    /// cannot disagree with what typing the call will conclude.
    fn predicted_ty(&mut self, e: &'a Expression<'a>) -> Option<Ty> {
        let Expression::CallExpression(c) = e else { return None };
        let m = match &c.callee {
            // `createServer(...)` imported by name, and `setInterval(...)`,
            // which is a global and so has no symbol to look up at all: a name
            // that binds to nothing is one of the free functions, and those are
            // the surface with no name.
            Expression::Identifier(id) => match self.sym_of(id) {
                Some(sym) => {
                    let (module, member) = self.a.imports.get(&sym)?.clone();
                    crate::api::find(&module, &member)?
                }
                None => crate::api::find("", id.name.as_str())?,
            },
            // `http.createServer(...)` through the module object.
            Expression::StaticMemberExpression(m) => {
                let Some(Dep::Builtin(module)) = self.module_of(&m.object) else {
                    return None;
                };
                crate::api::find(module, m.property.name.as_str())?
            }
            _ => return None,
        };
        if m.ret_from.is_some() || m.lower.unbuilt(m.surface, m.name).is_some() {
            return None;
        }
        let t = (m.ret)(&Ty::Void);
        (t != Ty::Void && t != Ty::Num).then_some(t)
    }

    fn tc_var_decl(&mut self, decl: &'a VariableDeclaration<'a>) {
        // `using` and `await using` are Explicit Resource Management, which is
        // ES2027 and not built. They parsed as an ordinary binding and were
        // compiled as one, so the declaration succeeded and the disposal never
        // ran: a program that closed a handle at scope exit leaked it and was
        // told nothing. That is the divergence this project exists to refuse,
        // so it is refused by name until the disposal is built.
        //
        // `src/api/dispose.rs` carries what is in the way. The scope exit
        // itself is the interesting half: reverse declaration order, on the
        // throwing path as well as the normal one, which is where the release
        // this compiler already emits through its landing pads has to be
        // ordered against a call the program can see.
        if decl.kind == VariableDeclarationKind::AwaitUsing {
            self.err(
                decl.span,
                "`await using` is declared and not built: its disposal is awaited, so a \
                 scope holding one suspends where it exits and every path out of it \
                 becomes a state the coroutine has to carry. `using` is built; a resource \
                 that closes asynchronously wants an explicit `await` for now",
            );
        }
        for d in &decl.declarations {
            // A declarator that names a module was bound when imports were
            // collected. There is no value to check.
            if self.module_binding(d) {
                continue;
            }
            let mutable = decl.kind != VariableDeclarationKind::Const;
            if !matches!(d.id, BindingPattern::BindingIdentifier(_)) {
                let ty = match (&d.type_annotation, &d.init) {
                    (Some(a), Some(e)) => {
                        let want = self.resolve(&a.type_annotation);
                        let got = self.tc_expr(e, Some(&want));
                        self.check_assign(e.span(), &got, &want);
                        want
                    }
                    (Some(a), None) => self.resolve(&a.type_annotation),
                    (None, Some(e)) => self.tc_expr(e, None),
                    (None, None) => {
                        self.err(d.span, "a destructuring declaration needs an initializer");
                        Ty::Error
                    }
                };
                self.bind_pattern(&d.id, ty, mutable);
                continue;
            }
            let BindingPattern::BindingIdentifier(id) = &d.id else { continue };
            let ty = match (&d.type_annotation, &d.init) {
                (Some(a), Some(e)) => {
                    let want = self.resolve(&a.type_annotation);
                    // Bound before the initializer is typed, not after.
                    //
                    // `const server = http.createServer((req, res) => { ...
                    // server ... })` is the shape node's own documentation is
                    // written in, and it works there because the callback runs
                    // later: by the time it does, the binding exists. Typing
                    // the initializer first meant the body saw a name with no
                    // type yet and every use of it was an error.
                    //
                    // What makes this sound is that nothing here depends on
                    // the initializer: the annotation already said what the
                    // type is, and the check below still holds the initializer
                    // to it.
                    self.pre_bind(id, &want, decl.kind);
                    let got = self.init_scope(id, |me| me.tc_expr(e, Some(&want)));
                    self.check(e.span(), &got, &want);
                    want
                }
                (Some(a), None) => self.resolve(&a.type_annotation),
                (None, Some(e)) => {
                    // The same, for an initializer whose type can be known
                    // without reading it: a call to a member the table
                    // declares answers what its line says, and that is decided
                    // before any argument is typed. `predicted_ty` is where
                    // the conditions for that are.
                    if let Some(t) = self.predicted_ty(e) {
                        self.pre_bind(id, &t, decl.kind);
                    }
                    // An empty container looks at what is put into it, and
                    // what is put into it names this binding.
                    let here = self.binding_sym(id).map(|s| (s, None));
                    let outer = std::mem::replace(&mut self.bound_to, here);
                    let got = self.init_scope(id, |me| me.tc_expr(e, None));
                    self.bound_to = outer;
                    got
                }
                (None, None) => {
                    self.err(d.span, "declaration needs a type or an initializer");
                    Ty::Error
                }
            };
            let mut ty = ty;
            if ty == Ty::Void {
                self.err(d.span, "cannot declare a variable of type void");
            }
            // `const isStr = (v: string | number): v is string => ...`, which
            // is a closure rather than a declaration and so has no `FnSig` to
            // carry its guard. The binding names it, exactly as its type is
            // named by the binding.
            if let Some(s) = self.binding_sym(id) {
                let guard = match d.init.as_ref() {
                    Some(Expression::ArrowFunctionExpression(f)) => {
                        self.predicate_of(f.return_type.as_deref(), &f.params)
                    }
                    Some(Expression::FunctionExpression(f)) => {
                        self.predicate_of(f.return_type.as_deref(), &f.params)
                    }
                    _ => None,
                };
                if let Some(g) = guard {
                    self.a.var_predicate.insert(s, g);
                }
            }
            if let Some(s) = self.binding_sym(id) {
                // A name bound to an `Intl` construction carries which one, so
                // a `resolvedOptions()` reached on it finds the options that
                // were written. Only a `const`: a name that can be reassigned
                // is not one construction. Where it is not one, nothing is
                // recorded and the member says so rather than the binding.
                if decl.kind == VariableDeclarationKind::Const
                    && let Some(at) = d
                        .init
                        .as_ref()
                        .and_then(|e| self.a.intl_at.get(&e.node_id()).copied())
                    {
                        self.a.intl_of.insert(s, at);
                    }
                // A pattern has no runtime value, so a name bound to one is
                // the pattern rather than something holding it. Only a `const`:
                // a name that can be reassigned is not one pattern.
                if ty == Ty::Regex {
                    let bound = (decl.kind == VariableDeclarationKind::Const)
                        .then(|| d.init.as_ref().and_then(|e| self.regex_at(e)))
                        .flatten();
                    match bound {
                        // `g` and `y` are the two flags that make a pattern
                        // carry state: both read from `lastIndex` and both
                        // write it back, which is what walks a subject one
                        // match at a time. A compiled pattern has nowhere to
                        // keep that, so `while ((m = re.exec(s)) !== null)`
                        // answered the first match forever and `re.test(s)`
                        // never moved off it. A name bound to one is the object
                        // instead, which does keep it; a literal used where it
                        // is written is a fresh object in node too, so its
                        // `lastIndex` is always zero and it stays compiled.
                        Some(i) if self.a.regexes[i as usize].flags.stateful() => {
                            ty = Ty::RegExp;
                            if let Some(e) = d.init.as_ref() {
                                self.a.ty.insert(e.node_id(), Ty::RegExp);
                            }
                        }
                        Some(i) => {
                            self.a.regex_of.insert(s, i);
                        }
                        None => self.err(
                            d.span,
                            "a pattern is compiled where it is written, so it has to be a \
                             `const` bound to one written down",
                        ),
                    }
                }
                // `using r = x` calls `r[Symbol.dispose]()` at scope exit, so
                // the value has to have one. `null` and `undefined` are the
                // two the specification lets through and they dispose nothing,
                // which is how a resource that was not acquired is written.
                if decl.kind == VariableDeclarationKind::Using && !self.disposable(&ty) {
                    let shown = self.a.show(&ty).to_string();
                    self.err(
                        d.span,
                        format!(
                            "`using` disposes at scope exit, and a `{shown}` has no \
                             `[Symbol.dispose]()` to call; `null` and `undefined` are the \
                             two values it takes without one"
                        ),
                    );
                }
                self.set_var_ty(s, ty);
                self.a
                    .var_mut
                    .insert(s, decl.kind != VariableDeclarationKind::Const);
            }
        }
    }
}

/// What is known after an `if`, from what each branch left known.
///
/// A fact here is either a test that proved something or a store that made it
/// so, and the two join the same way: a path both branches agree about keeps
/// the agreement, and one they do not falls back to what was known before
/// them. A branch that cannot fall through contributes nothing at all.
fn join_branches(
    before: &Narrowed,
    then_side: Narrowed,
    then_exits: bool,
    else_side: Narrowed,
    else_exits: bool,
) -> Narrowed {
    match (then_exits, else_exits) {
        (true, true) => before.clone(),
        (true, false) => else_side,
        (false, true) => then_side,
        (false, false) => {
            let mut out: Narrowed = Narrowed::default();
            for (k, v) in &then_side {
                if else_side.get(k) == Some(v) {
                    out.insert(k.clone(), v.clone());
                } else if let Some(b) = before.get(k) {
                    out.insert(k.clone(), b.clone());
                }
            }
            for (k, b) in before {
                out.entry(k.clone()).or_insert_with(|| b.clone());
            }
            out
        }
    }
}

/// A container written with nothing in it and nothing said about what it
/// holds, which is a question rather than a type.
fn empty_container(e: &Expression<'_>) -> bool {
    match e {
        Expression::ArrayExpression(a) => a.elements.is_empty(),
        Expression::NewExpression(n) => {
            let Expression::Identifier(id) = &n.callee else { return false };
            n.type_arguments.is_none()
                && n.arguments.is_empty()
                && matches!(id.name.as_str(), "Set" | "Map" | "WeakSet" | "WeakMap")
        }
        _ => false,
    }
}

/// Conservative "every path returns" check: enough to catch the common shapes
/// without building a CFG.
impl Infer<'_> {
    /// The switches in this file that name every value their discriminant can
    /// take, as the predicate the returns analysis asks.
    pub(super) fn exhaustive_in(&self, file: u32) -> impl Fn(u32) -> bool + '_ {
        let set = &self.exhaustive;
        move |start| set.contains(&(file, start))
    }
}

/// Whether a body may fall off the end.
///
/// `void` and `never` are the obvious ones. A union that admits the absence is
/// the third: `void | Promise<void>` resolves to `Promise<void> | undefined`
/// here, and a handler declared that way answers by returning nothing.
pub fn voidable_ret(ret: &Ty) -> bool {
    *ret == Ty::Void || *ret == Ty::Never || ret.nullish().is_some_and(|n| n.undef)
}

/// Whether a switch at this offset was proved to name every value its
/// discriminant can take. See the `SwitchStatement` arm of `tc_stmt`.
pub(super) type Exhaustive<'x> = &'x dyn Fn(u32) -> bool;

pub(super) fn always_returns(stmts: &[Statement<'_>], ex: Exhaustive<'_>) -> bool {
    stmts.iter().any(|s| stmt_returns(s, ex))
}

/// Whether nothing after this statement in its block can be reached.
///
/// Wider than `stmt_returns`, and for a different question: that one asks
/// whether a function answered, which `continue` does not, and this asks
/// whether the rest of the block runs, which it does not. It is what makes
/// `if (x === undefined) continue;` narrow the rest of a loop body the way an
/// early `return` narrows the rest of a function.
pub(super) fn stmt_exits(s: &Statement<'_>) -> bool {
    match s {
        Statement::BreakStatement(_) | Statement::ContinueStatement(_) => true,
        Statement::BlockStatement(b) => b.body.iter().any(stmt_exits),
        Statement::IfStatement(i) => {
            i.alternate.as_ref().is_some_and(|a| stmt_exits(&i.consequent) && stmt_exits(a))
        }
        Statement::LabeledStatement(l) => stmt_exits(&l.body),
        // Whether the rest of a block runs is not a question about types, so
        // a switch here is read by its `default` alone.
        other => stmt_returns(other, &|_| false),
    }
}

pub(super) fn stmt_returns(s: &Statement<'_>, ex: Exhaustive<'_>) -> bool {
    match s {
        Statement::ReturnStatement(_) | Statement::ThrowStatement(_) => true,
        Statement::BlockStatement(b) => always_returns(&b.body, ex),
        Statement::IfStatement(i) => {
            i.alternate
                .as_ref()
                .is_some_and(|a| stmt_returns(&i.consequent, ex) && stmt_returns(a, ex))
        }
        Statement::WhileStatement(w) => {
            matches!(&w.test, Expression::BooleanLiteral(b) if b.value) && !has_break(&w.body)
        }
        Statement::ForStatement(f) => f.test.is_none() && !has_break(&f.body),
        Statement::LabeledStatement(l) => stmt_returns(&l.body, ex),
        // A `default` catches whatever the arms did not name, and a switch
        // that names every value its discriminant can take leaves nothing for
        // one to catch. Either way no arm may fall out.
        Statement::SwitchStatement(s) => {
            (s.cases.iter().any(|c| c.test.is_none()) || ex(s.span.start))
                && s.cases
                    .iter()
                    .all(|c| c.consequent.is_empty() || always_returns(&c.consequent, ex))
        }
        Statement::TryStatement(t) => {
            always_returns(&t.block.body, ex)
                && t.handler.as_ref().is_none_or(|h| always_returns(&h.body.body, ex))
        }
        _ => false,
    }
}

fn has_break(s: &Statement<'_>) -> bool {
    match s {
        Statement::BreakStatement(_) => true,
        Statement::BlockStatement(b) => b.body.iter().any(has_break),
        Statement::IfStatement(i) => {
            has_break(&i.consequent) || i.alternate.as_ref().is_some_and(has_break)
        }
        _ => false,
    }
}

/// Whether a value of `got` *is* a value of `want`, with the same pointer and
/// the same release.
///
/// The subtyping relations this compiler has where nothing is converted: the
/// value that arrives is the value that is stored, and whoever releases the
/// slot runs the same operation either way. Everything else `compatible` knows
/// changes the value on the way through, by building a witness, by copying a
/// layout into a map, or by putting it in a box.
///
/// It lives here rather than in `compatible_inner` because the builder needs
/// the same answer and has no `Infer`. A union member is chosen by it: a value
/// the checker accepted has to find the slot it goes in, and one that goes in
/// untagged reads back as tag zero and is never released. That was a `Buffer`
/// widened into `string | Uint8Array` leaking sixty-seven bytes a turn, with
/// the checker taking the assignment through a rule the builder did not have.
pub fn sub_member(a: &Analysis, got: &Ty, want: &Ty) -> bool {
    match (got.inner(), want.inner()) {
        // A `Buffer` under a `Uint8Array` is not here: it is in
        // `Ty::assignable_to`, which both readers of this ask first. One rule
        // in one place, and this is the second half of it rather than a copy.
        // The four event surfaces are each an `Event`, which is what makes
        // `dispatchEvent(new CustomEvent(...))` compile and what a listener's
        // parameter is declared as. One `TsEvent` carries all five, so which
        // it is, is a field rather than a layout, and the release is one
        // operation. Nothing goes the other way: an `Event` has no `detail`.
        (g, Ty::Event) if crate::ty::event_subtype_test(g).is_some() => true,
        // Fields are laid out base first, so a `Derived*` is a valid `Base*`.
        // Subclassing is what makes a class polymorphic, so the base's release
        // goes through the vtable and runs the derived one; `same_slot` says
        // the same thing where a slot rather than a union is being filled.
        (Ty::Class(x), Ty::Class(y)) => Infer::derives_from(a, x, y),
        _ => false,
    }
}
