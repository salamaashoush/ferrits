//! Pass B: the representation fixpoint, which decides whether a `number` is
//! carried as an integer or a double. Demotion only, so it converges.

use std::sync::Arc;
use super::*;
use oxc_ast::AstKind;

impl<'a> Infer<'a> {
    fn repr_receiver(&self, node: NodeId) -> Option<Ty> {
        self.ty_at_opt(node).map(|ty| ty.inner().clone())
    }

    /// The class whose statics a member of this object names, and whether
    /// the object is that class and no other: written by name it is, and
    /// arriving as a value it may be any class below.
    fn statics_of(&self, object: &Expression<'a>) -> Option<(String, bool)> {
        if let Some(class) = self.class_value(object) {
            return Some((class, true));
        }
        match self.repr_receiver(object.node_id())? {
            Ty::Fn(sig) => crate::infer::class_constructed(&sig).map(|class| (class, false)),
            _ => None,
        }
    }

    /// How a static field reads through this class: an integer only where
    /// every class the value may be holds it as one.
    fn static_repr(&self, class: &str, name: &str, exact: bool) -> Repr {
        let arms = self.a.static_arms(class, name, false, exact);
        let integral = !arms.is_empty()
            && arms.iter().all(|arm| match &arm.target {
                crate::infer::StaticTarget::Global { field, .. }
                | crate::infer::StaticTarget::Slot { field, .. } => field.repr == Repr::Int,
                _ => false,
            });
        if integral { Repr::Int } else { Repr::F64 }
    }

    /// A double stored into a static through this class, which every field
    /// the store may reach has to be able to hold.
    fn demote_static(&mut self, class: &str, name: &str, exact: bool) {
        for arm in self.a.static_arms(class, name, true, exact) {
            let (crate::infer::StaticTarget::Global { owner, .. }
            | crate::infer::StaticTarget::Slot { owner, .. }) = arm.target
            else {
                continue;
            };
            if let Some(f) = self
                .a
                .classes
                .get_mut(&owner)
                .and_then(|ci| ci.statics.iter_mut().find(|f| f.name == name))
                && f.repr != Repr::F64
            {
                f.repr = Repr::F64;
                self.changed = true;
            }
        }
    }

    /// How an element of `T[]` is held under the current assumptions.
    fn elem_r(&self, elem: &Ty) -> Repr {
        if self.force_f64 { Repr::F64 } else { self.a.elem_repr(elem) }
    }

    /// Give up on holding array elements as integers, for the whole program.
    ///
    /// Called from every site that can put a `number` into an array payload
    /// without proving it integral, and from every site that hands back an
    /// array the compiler did not fill itself. Missing one is a wrong answer
    /// rather than a slow one, which is why `build.rs::elem_convert` refuses
    /// to truncate: a site missed here surfaces as a compile error naming the
    /// expression instead of a silently rounded element.
    fn demote_elem(&mut self) {
        if self.a.num_elem != Repr::F64 {
            self.a.num_elem = Repr::F64;
            self.changed = true;
        }
    }

    /// The element type of `e`'s array type, when it has one.
    fn arr_elem(&self, e: &'a Expression<'a>) -> Option<Ty> {
        match self.ty_at_opt(e.node_id()).as_ref().map(|t| t.inner()) {
            Some(Ty::Array(el)) => Some((**el).clone()),
            _ => None,
        }
    }

    /// Whether a value of this type is, resolves to, or is a runtime-built
    /// record holding an array of numbers.
    fn num_array(&self, t: &Ty) -> bool {
        match t.inner() {
            Ty::Array(e) => e.is_num(),
            Ty::Promise(p) => self.num_array(p),
            Ty::Shape(s)
                if self.a.shapes[*s as usize]
                    .name
                    .as_deref()
                    .is_some_and(|n| n.starts_with("@rec ")) =>
            {
                self.a.shapes[*s as usize].fields.iter().any(|f| self.num_array(&f.ty))
            }
            _ => false,
        }
    }

    /// Whether this expression hands back an array whose payload some other
    /// site in the program wrote.
    ///
    /// A reference to an existing array is always safe: whichever site built
    /// it is checked in its own right. What is not safe is a fresh array the
    /// runtime filled, because the runtime writes numbers as doubles and knows
    /// nothing of the representation the fixpoint chose.
    fn borrows_payload(&self, e: &'a Expression<'a>) -> bool {
        let c = match e {
            Expression::CallExpression(c) => c,
            // Anything that is not a call is naming an array rather than
            // making one, apart from a literal and a `new`, which their own
            // arms handle.
            Expression::NewExpression(_) => return false,
            _ => return true,
        };
        match &c.callee {
            // A user function, a method, or a value of function type: the
            // array is built inside a body this pass also walks.
            Expression::Identifier(_) => true,
            Expression::StaticMemberExpression(m) => {
                if self.module_of(&m.object).is_some() {
                    return true;
                }
                match self.ty_at_opt(m.object.node_id()).as_ref().map(|t| t.inner()) {
                    // `filter`, `slice` and friends copy a payload the
                    // compiler laid out. `map` fills a fresh one, and whether
                    // that is safe depends on the callback, which `rp_call`
                    // asks about in its own right.
                    Some(Ty::Array(_)) | Some(Ty::Class(_)) => true,
                    _ => false,
                }
            }
            _ => false,
        }
    }

    /// A `Map` or a `Set`, which `for...of` and `forEach` walk in place.
    fn is_table(t: Option<&Ty>) -> bool {
        t.is_some_and(|t| matches!(t.inner(), Ty::Map(..) | Ty::Set(_)))
    }

    /// Give up on integer elements because a Map, a Set or an iterator is
    /// about to be snapshotted into an array.
    ///
    /// The runtime holds a map value in a raw eight-byte slot and a set member
    /// as a key, and `ts_map_keys` and `ts_map_values` copy those slots
    /// verbatim. A number in one of them is a double, so the array that comes
    /// back holds doubles whatever the fixpoint decided.
    fn demote_for_snapshot(&mut self, t: &Ty) {
        let holds_num = match t.inner() {
            // An `AsyncGen` carries its values through a promise, which a
            // program's own `resolve` hands a `double` to, so a number that
            // came out of one is a double whatever the rest of the program
            // decided. A `Set`, a `Map` and an iterator are the runtime's own
            // containers and it writes doubles into them.
            //
            // A synchronous generator is neither. `ts_gen_yield` takes an
            // `i64` and `ts_gen_value` answers one, and the runtime never
            // looks at the bits: both ends are this compiler's, so the
            // fixpoint decides the element the way it decides an array's.
            // Forcing the double here made every integer loop over a generator
            // convert on the way out, and `(s + v) % n` a call to `fmod`.
            Ty::Set(e) | Ty::Iter(e) | Ty::AsyncGen(e) => e.is_num(),
            Ty::Map(k, v) => k.is_num() || v.is_num(),
            Ty::Dict(v) => v.is_num(),
            _ => false,
        };
        if holds_num {
            self.demote_elem();
        }
    }

    /// The same question `demote_for_snapshot` asks, of everything a value
    /// reaches: `JSON.stringify` walks the whole document, so a record of
    /// numbers three fields down is a snapshot the runtime fills just as much
    /// as one passed in directly.
    fn demote_for_written(&mut self, t: &Ty) {
        if self.a.num_elem == Repr::F64 {
            return;
        }
        fn any_layout_snapshots_num(a: &Analysis, cache: &mut Option<bool>) -> bool {
            if let Some(held) = *cache {
                return held;
            }
            fn snapshots_numbers(t: &Ty) -> bool {
                match t.inner() {
                    Ty::Set(e) | Ty::Iter(e) | Ty::AsyncGen(e) => {
                        e.is_num() || snapshots_numbers(e)
                    }
                    Ty::Map(k, v) => k.is_num() || v.is_num() || snapshots_numbers(v),
                    Ty::Dict(v) => v.is_num() || snapshots_numbers(v),
                    Ty::Array(e) | Ty::Promise(e) => snapshots_numbers(e),
                    Ty::Tuple(parts) => parts.iter().any(snapshots_numbers),
                    _ => false,
                }
            }
            let held = a
                .shapes
                .iter()
                .flat_map(|sh| sh.fields.iter())
                .chain(a.classes.values().flat_map(|class| class.fields.iter()))
                .any(|f| snapshots_numbers(&f.ty));
            *cache = Some(held);
            held
        }
        fn needs_demote(
            a: &Analysis,
            cache: &mut Option<bool>,
            t: &Ty,
            seen: &mut HashSet<u32>,
        ) -> bool {
            let holds_num = match t.inner() {
                Ty::Set(e) | Ty::Iter(e) | Ty::AsyncGen(e) => e.is_num(),
                Ty::Map(k, v) => k.is_num() || v.is_num(),
                Ty::Dict(v) => v.is_num(),
                _ => false,
            };
            if holds_num {
                return true;
            }
            match t.inner() {
                Ty::Array(e) | Ty::Promise(e) | Ty::Set(e) | Ty::Iter(e) => {
                    needs_demote(a, cache, e, seen)
                }
                Ty::Map(_, v) | Ty::Dict(v) => needs_demote(a, cache, v, seen),
                Ty::Tuple(parts) => parts.iter().any(|p| needs_demote(a, cache, p, seen)),
                Ty::Shape(i) => {
                    if !seen.insert(*i) {
                        return false;
                    }
                    a.shapes[*i as usize]
                        .fields
                        .iter()
                        .any(|f| needs_demote(a, cache, &f.ty, seen))
                }
                // A value whose type only the run knows, an `unknown` or what a
                // view stands in front of, is written as whichever layout it
                // turns out to be, so a snapshot any layout or class in the
                // program reaches is one this write may take.
                Ty::Unknown | Ty::Any | Ty::Iface(_) | Ty::Indexed { .. } | Ty::Described => {
                    any_layout_snapshots_num(a, cache)
                }
                Ty::Sum(_)
                    if a.tagged_members(t.inner())
                        .is_some_and(|members| members.contains(&Ty::Described)) =>
                {
                    any_layout_snapshots_num(a, cache)
                }
                _ => false,
            }
        }
        if needs_demote(
            &self.a,
            &mut self.any_layout_snapshots_num,
            t,
            &mut HashSet::default(),
        ) {
            self.demote_elem();
        }
    }

    /// What a document's numbers are wherever a type says one goes: doubles,
    /// `JSON.parse` having no other kind. Every number the type reaches is one
    /// the reader writes, so none of them may have settled on an integer.
    ///
    /// Structural shape fields are already pinned to `Repr::F64` before Pass B,
    /// so only `num_elem` can change here.
    fn demote_for_read(&mut self, t: &Ty) {
        if self.a.num_elem == Repr::F64 {
            return;
        }
        fn needs_f64_elem(a: &Analysis, t: &Ty, seen: &mut HashSet<u32>) -> bool {
            match t.inner() {
                Ty::Array(e) | Ty::Dict(e) => e.inner().is_num() || needs_f64_elem(a, e, seen),
                Ty::Shape(i) => {
                    if !seen.insert(*i) {
                        return false;
                    }
                    a.shapes[*i as usize]
                        .fields
                        .iter()
                        .any(|f| needs_f64_elem(a, &f.ty, seen))
                }
                _ => false,
            }
        }
        if needs_f64_elem(&self.a, t, &mut HashSet::default()) {
            self.demote_elem();
        }
    }

    /// An array asserted to hold numbers, where its own type holds something
    /// wider, stays the array it was. Its slots are doubles, an absence and a
    /// tag each needing the whole word, so the numbers of the asserted type
    /// are doubles with them.
    fn demote_for_assertion(&mut self, got: &Ty, want: &Ty) {
        match (got.inner(), want.inner()) {
            (Ty::Array(from), Ty::Array(to)) | (Ty::Dict(from), Ty::Dict(to)) => {
                if to.is_num() && !from.is_num() {
                    self.demote_elem();
                }
                self.demote_for_assertion(&Arc::clone(from), &Arc::clone(to));
            }
            (Ty::Promise(from), Ty::Promise(to)) => self.demote_for_assertion(&Arc::clone(from), &Arc::clone(to)),
            _ => {}
        }
    }

    /// Mark an inline callback and say what the loop feeds each parameter.
    ///
    /// The narrowing happens in the callee's prologue, so the only thing that
    /// has to hold is that every value arriving really is integral: a `fptosi`
    /// of anything else rounds. That is why the feed is the payload's own
    /// representation rather than a guess.
    fn feed_callback(&mut self, arg: Option<&'a Expression<'a>>, feeds: &[Repr]) {
        let Some(arg) = arg else { return };
        let params = match arg {
            Expression::ArrowFunctionExpression(f) => &f.params,
            Expression::FunctionExpression(f) => &f.params,
            // A callback named rather than written here has other callers,
            // and they hand it whatever they like.
            _ => return,
        };
        let node = arg.node_id();
        if self.lam(node).is_none() {
            return;
        }
        self.elem_cb.insert(node);
        for (p, feed) in params.items.iter().zip(feeds) {
            if *feed != Repr::F64 {
                continue;
            }
            let BindingPattern::BindingIdentifier(id) = &p.pattern else { continue };
            if let Some(s) = self.binding_sym(id)
                && self.var_ty_of(s).is_some_and(|t| t.is_num())
            {
                self.demote_var(s);
            }
        }
    }

    /// The representation a callback's returned value actually has, ignoring
    /// the closure ABI that widens every number to a double on the way out.
    fn callback_nat_ret(&self, arg: Option<&'a Expression<'a>>) -> Repr {
        let Some(arg) = arg else { return Repr::F64 };
        let node = match arg {
            Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_) => {
                arg.node_id()
            }
            // A callback the pass cannot see the body of proves nothing.
            _ => return Repr::F64,
        };
        self.lam(node).map(|l| l.nat_ret).unwrap_or(Repr::F64)
    }

    /// Each parameter of function type whose every reference is the callee of
    /// a call, which is the only shape `fed` can speak for. A generic
    /// function is left out: its instantiations share the parameter's symbol
    /// under different keys, and a call of one would not feed the others.
    fn register_fed(&mut self, key: &str, params: &'a FormalParameters<'a>, tys: &[Ty]) {
        for (i, (p, ty)) in params.items.iter().zip(tys).enumerate() {
            if !matches!(ty, Ty::Fn(sig) if !sig.any) {
                continue;
            }
            let BindingPattern::BindingIdentifier(id) = &p.pattern else { continue };
            let Some(sym) = self.binding_sym(id) else { continue };
            if self.fed.contains_key(&sym) {
                continue;
            }
            let open = p.initializer.is_some() || !self.only_called(sym) || self.entry_widened.contains(key);
            self.fed.insert(sym, Fed { args: Vec::new(), arity: None, ret: Repr::Int, open });
            self.fed_of.entry(key.to_string()).or_default().push((i, sym));
            self.changed = true;
        }
    }

    fn open_fed(&mut self, sym: SymbolId) {
        if let Some(fed) = self.fed.get_mut(&sym)
            && !fed.open
        {
            fed.open = true;
            self.changed = true;
        }
    }

    /// Whether every reference to a binding is the callee of a call: never
    /// written, never read as a value, never in parentheses.
    fn only_called(&self, sym: SymbolId) -> bool {
        use oxc_span::GetSpan;
        let sem = self.sem();
        let scoping = sem.scoping();
        let Some(local) = sym.index().checked_sub(self.graph.unit(self.file).sym_base) else { return false };
        if local >= scoping.symbols_len() {
            return false;
        }
        let nodes = sem.nodes();
        scoping.get_resolved_references(SymbolId::from_usize(local)).all(|r| {
            let at = nodes.kind(r.node_id()).span();
            !r.is_write()
                && matches!(nodes.parent_kind(r.node_id()), AstKind::CallExpression(call) if call.callee.span() == at)
        })
    }

    /// A call through a parameter `fed` speaks for: what it passes joins the
    /// parameter's feed, and what it answers is what every lambda handed over
    /// computes, while nothing has opened the parameter.
    fn rp_fed_call(&mut self, sym: SymbolId, c: &'a CallExpression<'a>) -> Repr {
        let mut passed = Vec::new();
        let mut spread = false;
        for arg in &c.arguments {
            match arg.as_expression() {
                Some(e) => passed.push(self.rp_expr(e)),
                None => spread = true,
            }
        }
        if spread {
            self.open_fed(sym);
        }
        let returns_num = self
            .ty_at_opt(c.callee.node_id())
            .is_some_and(|t| matches!(t.inner(), Ty::Fn(sig) if sig.ret.is_num()));
        let Some(fed) = self.fed.get_mut(&sym) else { return Repr::F64 };
        let mut changed = false;
        if fed.arity.is_none_or(|a| passed.len() < a) {
            fed.arity = Some(passed.len());
            changed = true;
        }
        for (k, r) in passed.iter().enumerate() {
            if k >= fed.args.len() {
                fed.args.resize(k + 1, Repr::Int);
            }
            if *r == Repr::F64 && fed.args[k] != Repr::F64 {
                fed.args[k] = Repr::F64;
                changed = true;
            }
        }
        let answer = if fed.open || !returns_num { Repr::F64 } else { fed.ret };
        self.changed |= changed;
        answer
    }

    /// The lambdas a call of a function hands to the parameters `fed` speaks
    /// for, each fed what the body's calls pass before it is walked, and each
    /// one's result joined into what those calls answer. Anything else in
    /// that position opens the parameter.
    fn feed_named_call(&mut self, key: &str, c: &'a CallExpression<'a>) {
        let Some(params) = self.fed_of.get(key).cloned() else { return };
        let spread_at = c.arguments.iter().position(|a| a.as_expression().is_none());
        for (i, sym) in params {
            let Some(fed) = self.fed.get(&sym).cloned() else { continue };
            let arg = c.arguments.get(i).filter(|_| spread_at.is_none_or(|s| s > i)).and_then(|a| a.as_expression());
            let lambda = arg.filter(|e| {
                matches!(e, Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_))
                    && self.lam(e.node_id()).is_some()
            });
            let Some(lambda) = lambda else {
                self.open_fed(sym);
                continue;
            };
            let count = match lambda {
                Expression::ArrowFunctionExpression(f) => f.params.items.len(),
                Expression::FunctionExpression(f) => f.params.items.len(),
                _ => 0,
            };
            let feeds: Vec<Repr> = (0..count)
                .map(|k| {
                    if fed.open || fed.arity.is_some_and(|a| k >= a) {
                        Repr::F64
                    } else {
                        fed.args.get(k).copied().unwrap_or(Repr::Int)
                    }
                })
                .collect();
            self.feed_callback(Some(lambda), &feeds);
            if self.callback_nat_ret(Some(lambda)) == Repr::F64
                && let Some(fed) = self.fed.get_mut(&sym)
                && fed.ret != Repr::F64
            {
                fed.ret = Repr::F64;
                self.changed = true;
            }
        }
    }

    /// Build Pass-B lookup tables once before the representation fixpoint runs.
    pub(super) fn prepare_repr_pass(&mut self) {
        self.scope0_instance.clear();
        for inst in &self.a.instances {
            if inst.scope == 0 {
                self.scope0_instance.entry(inst.node).or_insert_with(|| inst.key.clone());
            }
        }
        self.method_ast_by_node.clear();
        let mut method_files: HashSet<FileId> = HashSet::default();
        for inst in &self.a.method_instances {
            if method_files.insert(inst.file) {
                let body = &self.graph.unit(inst.file).program.body;
                for t in crate::loader::top_level(body) {
                    if let Some((c, _)) = t.as_class() {
                        for el in &c.body.body {
                            if let ClassElement::MethodDefinition(m) = el {
                                self.method_ast_by_node
                                    .entry((inst.file, m.node_id()))
                                    .or_insert(&**m);
                            }
                        }
                    }
                }
            }
        }
    }

    pub(super) fn repr_pass(&mut self, program: &'a Program<'a>) {
        for top in crate::loader::top_level(&program.body) {
            match top {
                crate::loader::Top::Fn(f) => {
                    let Some(id) = &f.id else { continue };
                    // A generic function has no name in scope: what it is
                    // called is decided per set of type arguments, and the
                    // first instantiation is the one that types into the
                    // program's own maps. The rest are walked by
                    // `rp_fn_instances`, each under its own scope, because two
                    // instantiations need not hold a number the same way: a
                    // `T` that is a `number` in one and a `string` in the
                    // other decides that for the body.
                    let name = match self.fn_key(id.name.as_str()).cloned() {
                        Some(n) => n,
                        None => {
                            let node = f.node_id();
                            match self.scope0_instance.get(&node).cloned() {
                                Some(k) => k,
                                None => continue,
                            }
                        }
                    };
                    let Some(sig) = self.a.fns.get(&name).cloned() else { continue };
                    if f.type_parameters.is_none() {
                        self.register_fed(&name, &f.params, &sig.params);
                    }
                    let prev = self.cur_fn.replace(FnKey::Free(name));
                    self.this_sym.extend(sig.receiver.clone());
                    self.bind_param_reprs(&f.params, &sig.params, &sig.param_repr);
                    if let Some(b) = &f.body {
                        for s in &b.statements {
                            self.rp_stmt(s);
                        }
                    }
                    if sig.receiver.is_some() {
                        self.this_sym.pop();
                    }
                    self.cur_fn = prev;
                }
                crate::loader::Top::Class(c, name) => self.rp_class(c, name),
                // The same question for the arrow a `const` binds, whose first
                // instantiation types into the program's own maps the way a
                // generic function's does. There is no name in scope to look a
                // signature up by, so the instance list is the only way in.
                crate::loader::Top::Arrow(a, ..) => {
                    let node = a.node_id();
                    let Some(key) = self.scope0_instance.get(&node).cloned() else {
                        continue;
                    };
                    self.rp_generic_body(GenericSyntax::Arrow(a), key);
                }
                crate::loader::Top::Stmt(other) => self.rp_stmt(other),
            }
        }
    }

    /// One generic body, under the signature its instantiation was given.
    fn rp_generic_body(&mut self, g: GenericSyntax<'a>, key: String) {
        let Some(sig) = self.a.fns.get(&key).cloned() else { return };
        let prev = self.cur_fn.replace(FnKey::Free(key));
        self.this_sym.extend(sig.receiver.clone());
        self.bind_param_reprs(g.params(), &sig.params, &sig.param_repr);
        match g.body() {
            Some(LamBody::Block(b)) => {
                for s in &b.statements {
                    self.rp_stmt(s);
                }
            }
            Some(LamBody::Expr(e)) => {
                let r = self.rp_expr(e);
                self.demote_ret(r);
            }
            None => {}
        }
        if sig.receiver.is_some() {
            self.this_sym.pop();
        }
        self.cur_fn = prev;
    }

    fn bind_param_reprs(&mut self, params: &'a FormalParameters<'a>, tys: &[Ty], reprs: &[Repr]) {
        self.bind_param_reprs_at(params, tys, reprs, false)
    }

    /// `abi_free` says the parameters are not pinned to the representation the
    /// signature declares, because the one caller narrows on entry instead.
    fn bind_param_reprs_at(
        &mut self,
        params: &'a FormalParameters<'a>,
        tys: &[Ty],
        reprs: &[Repr],
        abi_free: bool,
    ) {
        for ((p, ty), r) in params.items.iter().zip(tys).zip(reprs) {
            if let Some(init) = &p.initializer {
                let ir = self.rp_expr(init);
                if let BindingPattern::BindingIdentifier(id) = &p.pattern
                    && let Some(sym) = self.binding_sym(id)
                {
                    // `inner()`, because the representation of a
                    // parameter is about its payload and not about
                    // whether it is there. A default puts the absence in
                    // the ABI type, so `is_num` answers false for
                    // `Opt(Num)` and `(n: number = 0.5) => n * 4` never
                    // demoted: the fraction was truncated to `0`. The two
                    // field paths already read it this way.
                    if ir == Repr::F64 && ty.inner().is_num() {
                        self.demote_var(sym);
                    }
                }
                // Outside the binding-identifier test, because a destructured
                // parameter has a default too and the slot is the same one.
                if ir == Repr::F64 && ty.inner().is_num() {
                    let i = params
                        .items
                        .iter()
                        .position(|q| std::ptr::eq(q, p))
                        .unwrap_or(0);
                    self.demote_param(i, Repr::F64);
                }
            }
            // `function area({ x, y }: Point)` binds each name to a field, so
            // each takes that field's representation. Without this the
            // parameter pattern was skipped and every name in it kept the
            // integer it defaults to: `area(new Point(1.5, 2))` answered 2.
            // The same rule as a destructuring `const`, in the other place a
            // pattern can be written.
            if let BindingPattern::ObjectPattern(o) = &p.pattern {
                for prop in &o.properties {
                    let Some(name) = crate::infer::field_name(&prop.key) else { continue };
                    let BindingPattern::BindingIdentifier(id) = &prop.value else {
                        continue;
                    };
                    let Some(s) = self.binding_sym(id) else { continue };
                    if !self.var_ty_of(s).is_some_and(|t| t.inner().is_num()) {
                        continue;
                    }
                    if self.member_repr(Some(ty), &name) == Repr::F64 {
                        self.demote_var(s);
                    }
                }
                continue;
            }
            let BindingPattern::BindingIdentifier(id) = &p.pattern else { continue };
            let Some(s) = self.binding_sym(id) else { continue };
            if ty.inner().is_num() && *r == Repr::F64 && !abi_free {
                self.a.var_repr.insert(s, Repr::F64);
            }
            // A parameter the body assigned a double to is a double from the
            // call on: the builder holds a parameter as its signature passes
            // it, so `flag = flag / 4` stored the quotient back as an integer.
            if ty.inner().is_num() && *r != Repr::F64 && !abi_free && self.var_r(s) == Repr::F64 {
                let i = params.items.iter().position(|q| std::ptr::eq(q, p)).unwrap_or(0);
                self.demote_param(i, Repr::F64);
            }
        }
    }

    fn rp_class(&mut self, class: &'a Class<'a>, name: &str) {
        // A generic one has no members under that name: each instantiation is
        // walked on its own, from the list the checker recorded.
        if class.type_parameters.is_some() {
            return;
        }
        let Some(cname) = self.class_key(name).cloned() else { return };
        self.rp_class_body(class, &cname);
    }

    /// Every instantiation of a generic function past the first, each under
    /// the scope its body was typed in.
    ///
    /// The first is walked with the file it was declared in, from `repr_pass`
    /// above, because it types into the program's own maps and everything
    /// downstream sees it as an ordinary function.
    /// Every extension body, with `this` bound to the receiver it was
    /// instantiated for.
    ///
    /// The same walk `rp_fn_instances` does one line down, and it has to
    /// happen: without it a body whose parameters the signature declares as
    /// `Repr::Int` is walked by nothing, and the pass that decides how a
    /// number is held never sees the one place it is read.
    pub(super) fn rp_ext_instances(&mut self) {
        for inst in self.a.ext_bodies.clone() {
            let Some(sig) = self.a.fns.get(&inst.key).cloned() else { continue };
            let save = self.file;
            let save_scope = self.scope;
            self.file = inst.body_file;
            self.scope = inst.scope;
            let body = &self.graph.unit(inst.body_file).program.body;
            let found = super::extend::ext_writes(body)
                .into_iter()
                .find(|w| w.func.node_id() == inst.body_node);
            if let Some(w) = found {
                let prev = self.cur_fn.replace(FnKey::Free(inst.key.clone()));
                let has_this = inst.recv != Ty::Void;
                if has_this {
                    self.this_sym.push(inst.recv.clone());
                }
                self.bind_param_reprs(&w.func.params, &sig.params, &sig.param_repr);
                if let Some(b) = &w.func.body {
                    for st in &b.statements {
                        self.rp_stmt(st);
                    }
                }
                if has_this {
                    self.this_sym.pop();
                }
                self.cur_fn = prev;
            }
            self.scope = save_scope;
            self.file = save;
        }
    }

    pub(super) fn rp_fn_instances(&mut self) {
        let mut by_file: HashMap<FileId, HashMap<NodeId, GenericSyntax<'a>>> = HashMap::default();
        for inst in self.a.instances.clone() {
            if inst.scope == 0 {
                continue;
            }
            let by_node = by_file.entry(inst.file).or_insert_with(|| {
                let body = &self.graph.unit(inst.file).program.body;
                let mut map = HashMap::default();
                for t in crate::loader::top_level(body) {
                    if let Some(f) = t.as_fn() {
                        map.insert(f.node_id(), GenericSyntax::Fn(f));
                    } else if let Some((a, _)) = t.as_arrow() {
                        map.insert(a.node_id(), GenericSyntax::Arrow(a));
                    }
                }
                map
            });
            if let Some(&g) = by_node.get(&inst.node) {
                let save_file = self.file;
                let save_scope = self.scope;
                self.file = inst.file;
                self.scope = inst.scope;
                self.rp_generic_body(g, inst.key);
                self.scope = save_scope;
                self.file = save_file;
            }
        }
    }

    /// Every instance of a generic function declared inside a body, each
    /// under the scope it was typed in.
    pub(super) fn rp_local_instances(&mut self) {
        for (file, scope, f) in self.local_instance_fns.clone() {
            let (save_file, save_scope) = (self.file, self.scope);
            self.file = file;
            self.scope = scope;
            self.rp_function(f);
            self.scope = save_scope;
            self.file = save_file;
        }
        for (file, scope, arrow) in self.local_instance_arrows.clone() {
            let (save_file, save_scope) = (self.file, self.scope);
            self.file = file;
            self.scope = scope;
            self.rp_expr(arrow);
            self.scope = save_scope;
            self.file = save_file;
        }
    }

    /// Every instantiation of a generic class, each under the scope its bodies
    /// were typed in.
    ///
    /// Unlike a generic function, two of these are not one body: `Box<number>`
    /// holds a `double` where `Box<bigint[]>` holds a pointer, and the field
    /// each one is stored through belongs to that class alone. So the fixpoint
    /// walks all of them rather than one and copying.
    pub(super) fn rp_class_instances(&mut self) {
        for inst in self.a.class_instances.clone() {
            if !self.evaluated.contains(&inst.file) {
                continue;
            }
            let save_file = self.file;
            let save_scope = self.scope;
            self.file = inst.file;
            self.scope = inst.scope;
            let found = self.graph.unit(inst.file).class_at(inst.node);
            if let Some(c) = found {
                self.rp_class_body(c, &inst.key);
            }
            self.scope = save_scope;
            self.file = save_file;
        }
    }

    /// Every instantiation of a generic method, under the scope it was typed
    /// in.
    ///
    /// The class walk cannot reach these: it looks a member up by the name it
    /// was written under and each of these is registered under a mangled one.
    /// Missing them is not a slow answer but a wrong one, the callee settling
    /// on an integer return while the call site still reads a double: `6` came
    /// back as `3e-323`, which is its own bit pattern.
    pub(super) fn rp_method_instances(&mut self) {
        for inst in self.a.method_instances.clone() {
            let Some(sig) =
                self.a.classes.get(&inst.class).and_then(|ci| ci.methods.get(&inst.member))
            else {
                continue;
            };
            let sig = sig.clone();
            let Some(&m) = self.method_ast_by_node.get(&(inst.file, inst.node)) else { continue };
            let Some(b) = &m.value.body else { continue };
            let save_file = self.file;
            let save_scope = self.scope;
            self.file = inst.file;
            self.scope = inst.scope;
            let prev = self
                .cur_fn
                .replace(FnKey::Method(inst.class.clone(), inst.member.clone()));
            self.bind_param_reprs(&m.value.params, &sig.params, &sig.param_repr);
            for s in &b.statements {
                self.rp_stmt(s);
            }
            self.cur_fn = prev;
            self.scope = save_scope;
            self.file = save_file;
        }
    }

    fn rp_class_body(&mut self, class: &'a Class<'a>, cname: &str) {
        let cname = cname.to_string();
        for el in &class.body.body {
            if let ClassElement::PropertyDefinition(p) = el
                && let (Some(v), Some(fname)) = (&p.value, field_name(&p.key))
            {
                let r = self.rp_expr(v);
                if p.r#static {
                    if r == Repr::F64
                        && let Some((owner, _)) = self.a.static_field(&cname, &fname)
                            && let Some(ci) = self.a.classes.get_mut(&owner)
                                && let Some(f) =
                                    ci.statics.iter_mut().find(|f| f.name == fname)
                                    && f.repr != Repr::F64 {
                                        f.repr = Repr::F64;
                                        self.changed = true;
                                    }
                    continue;
                }
                self.demote_field(&cname, &fname, r);
            }
        }
        for el in &class.body.body {
            let ClassElement::MethodDefinition(m) = el else { continue };
            let f = &m.value;
            if m.r#static {
                let Some(mname) = crate::infer::member_name(&self.a, &m.key) else { continue };
                let Some(key) = self.a.static_body_key(&cname, &mname, m.kind) else { continue };
                // A generic static is one body per set of type arguments, and
                // `rp_fn_instances` is what walks those.
                let Some(sig) = self.a.fns.get(&key).cloned() else { continue };
                let prev = self.cur_fn.replace(FnKey::Free(key));
                self.this_sym.extend(sig.receiver.clone());
                self.bind_param_reprs(&f.params, &sig.params, &sig.param_repr);
                if let Some(b) = &f.body {
                    for st in &b.statements {
                        self.rp_stmt(st);
                    }
                }
                if sig.receiver.is_some() {
                    self.this_sym.pop();
                }
                self.cur_fn = prev;
                continue;
            }
            self.this_sym.push(Ty::Class(cname.clone()));
            self.cur_class = Some(cname.clone());
            match m.kind {
                MethodDefinitionKind::Constructor => {
                    let (ctor, ctor_repr) = {
                        let ci = &self.a.classes[&cname];
                        (ci.ctor.clone(), ci.ctor_repr.clone())
                    };
                    self.bind_param_reprs(
                        &f.params,
                        ctor.as_deref().unwrap_or(&[]),
                        &ctor_repr,
                    );
                    // `constructor(public v: number)` declares a field and
                    // stores the parameter into it, and that store is
                    // synthesised rather than written, so walking the body
                    // never reaches it: the field stayed an integer whatever
                    // the call sites passed, and `new BoxN(2.5)` read back 2.
                    for (i, prm) in f.params.items.iter().enumerate() {
                        if !crate::infer::is_param_property(prm) {
                            continue;
                        }
                        let BindingPattern::BindingIdentifier(id) = &prm.pattern else {
                            continue;
                        };
                        let r = ctor_repr.get(i).copied().unwrap_or(Repr::F64);
                        self.demote_field(&cname, id.name.as_str(), r);
                    }
                    let prev = self.cur_fn.replace(FnKey::Ctor(cname.clone()));
                    if let Some(b) = &f.body {
                        for s in &b.statements {
                            self.rp_stmt(s);
                        }
                    }
                    self.cur_fn = prev;
                }
                MethodDefinitionKind::Method => {
                    let Some(mname) = crate::infer::member_name(&self.a, &m.key) else { continue };
                    // A method with type parameters of its own has no entry
                    // under the name it was written as: each instantiation is
                    // its own member and `rp_method_instances` walks them.
                    let Some(sig) = self.a.classes[&cname].methods.get(&mname).cloned()
                    else {
                        continue;
                    };
                    let prev = self.cur_fn.replace(FnKey::Method(cname.clone(), mname.clone()));
                    let saved_this = self.a.method_this.get(&sig.ll_name).cloned().and_then(|mt| {
                        self.this_sym.last_mut().map(|top| std::mem::replace(top, mt))
                    });
                    self.bind_param_reprs(&f.params, &sig.params, &sig.param_repr);
                    if let Some(b) = &f.body {
                        for s in &b.statements {
                            self.rp_stmt(s);
                        }
                    }
                    if let Some(orig) = saved_this
                        && let Some(top) = self.this_sym.last_mut()
                    {
                        *top = orig;
                    }
                    self.cur_fn = prev;
                }
                MethodDefinitionKind::Get | MethodDefinitionKind::Set => {
                    let Some(pname) = crate::infer::member_name(&self.a, &m.key) else {
                        self.cur_class = None;
                        self.this_sym.pop();
                        continue;
                    };
                    let table = if m.kind == MethodDefinitionKind::Get {
                        self.a.classes[&cname].getters.get(&pname).cloned()
                    } else {
                        self.a.classes[&cname].setters.get(&pname).cloned()
                    };
                    let Some(sig) = table else {
                        self.cur_class = None;
                        self.this_sym.pop();
                        continue;
                    };
                    // The same walk a method's body gets, and not `tc_seq`.
                    //
                    // `tc_seq` is the checker's walk; this is the
                    // representation pass, and a body walked by the wrong one
                    // never reaches `demote_ret`. What that produced was
                    // silent: a `#private` field demoted to a double by a
                    // fractional store kept a getter over it answering at the
                    // integer representation, so `get v() { return this.#v }`
                    // read the bits of a double as an `i64` and answered 0 for
                    // 0.25. A method reading the same field was right, which is
                    // what made it look like a getter problem rather than a
                    // pass that was never run.
                    let prefix = if m.kind == MethodDefinitionKind::Get { "$get" } else { "$set" };
                    let prev = self
                        .cur_fn
                        .replace(FnKey::Method(cname.clone(), format!("{prefix}.{pname}")));
                    self.bind_param_reprs(&f.params, &sig.params, &sig.param_repr);
                    if let Some(b) = &f.body {
                        for st in &b.statements {
                            self.rp_stmt(st);
                        }
                    }
                    self.cur_fn = prev;
                }
            }
            self.cur_class = None;
            self.this_sym.pop();
        }
    }

    /// A function whose entry something other than a call by name reaches
    /// takes its numbers as doubles.
    ///
    /// An integer parameter is a claim about every caller, and the fixpoint
    /// only sees the ones that name the function. A value of it, a view over
    /// its class, `bind`, `call` and `map(f)` all go through an entry that is
    /// handed whatever number the caller has, and narrowing that to the
    /// integer the direct callers happened to pass turned `[1.5].map(twice)`
    /// into `[2]`.
    fn widen_entry(&mut self, key: &str) {
        if self.entry_widened.insert(key.to_string()) {
            self.changed = true;
        }
        for (_, sym) in self.fed_of.get(key).cloned().unwrap_or_default() {
            self.open_fed(sym);
        }
        let Some(sig) = self.a.fns.get_mut(key) else { return };
        if self.a.native_fns.contains_key(&sig.ll_name) {
            return;
        }
        for (ty, repr) in sig.params.iter().zip(sig.param_repr.iter_mut()) {
            if ty.inner().is_num() && *repr != Repr::F64 {
                *repr = Repr::F64;
                self.changed = true;
            }
        }
    }

    fn widen_method_entry(&mut self, class: &str, method: &str) {
        let Some(sig) = self.a.classes.get_mut(class).and_then(|info| info.methods.get_mut(method)) else { return };
        for (ty, repr) in sig.params.iter().zip(sig.param_repr.iter_mut()) {
            if ty.inner().is_num() && *repr != Repr::F64 {
                *repr = Repr::F64;
                self.changed = true;
            }
        }
    }

    /// A name read where a value is wanted, which for a function's is its
    /// entry: the declaration's own, or the instantiation the position chose.
    fn function_read_as_value(&mut self, id: &IdentifierReference<'a>) {
        let key = self
            .a
            .fn_value
            .get(&(self.scope, id.node_id()))
            .cloned()
            .or_else(|| self.fn_key(id.name.as_str()).cloned());
        if let Some(key) = key {
            self.widen_entry(&key);
        }
    }

    /// `o.m` read rather than called: a method off an instance, a static off
    /// its class, a function off a module.
    fn member_read_as_value(&mut self, m: &'a StaticMemberExpression<'a>, prop: &str) {
        if let Some(class) = self.class_value(&m.object) {
            if let Some(key) = self.a.static_key(&class, prop) {
                self.widen_entry(&key);
            }
            return;
        }
        match self.ty_at_opt(m.object.node_id()).as_ref().map(Ty::inner) {
            Some(Ty::Class(class)) => {
                let class = class.clone();
                self.widen_method_entry(&class, prop);
            }
            Some(Ty::Fn(sig)) => {
                if let Some(class) = crate::infer::class_constructed(sig)
                    && let Some(key) = self.a.static_key(&class, prop)
                {
                    self.widen_entry(&key);
                }
            }
            Some(Ty::Module(Dep::File(file))) => {
                let key = self.exports[*file as usize].get(prop).and_then(|export| export.func.clone());
                if let Some(key) = key {
                    self.widen_entry(&key);
                }
            }
            _ => {}
        }
    }

    /// Every method a view can reach: a class with a viewed interface's
    /// members is called through that interface's table, which hands each
    /// number over as a double.
    pub(super) fn widen_viewed_methods(&mut self) {
        let mut reached: Vec<(String, String)> = Vec::new();
        {
            let mut widenable_by_method: HashMap<&str, Vec<usize>> = HashMap::default();
            for (cls_idx, class) in self.a.class_order.iter().enumerate() {
                let Some(info) = self.a.classes.get(class) else { continue };
                for (mname, sig) in &info.methods {
                    if sig
                        .params
                        .iter()
                        .zip(sig.param_repr.iter())
                        .any(|(ty, repr)| ty.inner().is_num() && *repr != Repr::F64)
                    {
                        widenable_by_method
                            .entry(mname.as_str())
                            .or_default()
                            .push(cls_idx);
                    }
                }
            }
            if widenable_by_method.is_empty() {
                return;
            }
            // A layout with a method is read through a table whoever holds it,
            // and one the relation viewed is too; the analysis's own set is only
            // filled once the checks are done.
            let viewed_ref = self.viewed.borrow();
            let views: Vec<u32> = (0..self.a.shapes.len() as u32)
                .filter(|i| {
                    self.a.is_method_shape(*i)
                        || self.a.viewed.contains(i)
                        || viewed_ref.contains(i)
                })
                .collect();
            drop(viewed_ref);
            if views.is_empty() {
                return;
            }
            let mut bound_by_class: HashMap<&str, HashSet<&str>> = HashMap::default();
            for (cls, prop) in self.a.bound_methods.keys() {
                bound_by_class
                    .entry(cls.as_str())
                    .or_default()
                    .insert(prop.as_str());
            }
            let relation = self.type_relation();
            let js_erased = relation.js_erased;
            let scratch = std::cell::RefCell::default();
            let relation = crate::relation::TypeRelation { viewed: &scratch, ..relation };
            let mut already_widened: HashSet<(usize, &str)> = HashSet::default();
            let mut candidates: Vec<usize> = Vec::new();
            let mut seen_cand: HashSet<usize> = HashSet::default();
            for view in views {
                let shape = &self.a.shapes[view as usize];
                let methods: Vec<&str> = shape
                    .fields
                    .iter()
                    .filter(|field| matches!(field.ty.inner(), Ty::Fn(_)))
                    .map(|field| field.name.as_str())
                    .collect();
                if methods.is_empty() {
                    continue;
                }
                candidates.clear();
                seen_cand.clear();
                for &m in &methods {
                    if let Some(cls_list) = widenable_by_method.get(m) {
                        for &cls_idx in cls_list {
                            if !already_widened.contains(&(cls_idx, m))
                                && seen_cand.insert(cls_idx)
                            {
                                candidates.push(cls_idx);
                            }
                        }
                    }
                }
                if candidates.is_empty() {
                    continue;
                }
                for &cls_idx in &candidates {
                    let class = &self.a.class_order[cls_idx];
                    if !js_erased
                        && let Some(ci) = self.a.classes.get(class)
                        && ci.instance_proto.is_none()
                    {
                        let bound = bound_by_class.get(class.as_str());
                        let missing_required = shape.fields.iter().any(|f| {
                            if f.optional || f.ty.is_opt() {
                                return false;
                            }
                            if matches!(f.ty.inner(), Ty::Fn(_)) {
                                !ci.methods.contains_key(&f.name)
                                    && !bound.is_some_and(|b| b.contains(f.name.as_str()))
                                    && ci.field(&f.name).is_none()
                                    && !ci.getters.contains_key(&f.name)
                                    && self.a.proto_slot(class, &f.name).is_none()
                            } else {
                                f.ty != Ty::Unknown
                                    && f.ty != Ty::Any
                                    && ci.field(&f.name).is_none()
                                    && !ci.getters.contains_key(&f.name)
                                    && self.a.proto_slot(class, &f.name).is_none()
                            }
                        });
                        if missing_required {
                            continue;
                        }
                    }
                    if relation.satisfies_view(&Ty::Class(class.clone()), view) {
                        for &method in &methods {
                            if already_widened.insert((cls_idx, method)) {
                                reached.push((class.clone(), method.to_string()));
                            }
                        }
                    }
                }
            }
        }
        for (class, method) in reached {
            self.widen_method_entry(&class, &method);
        }
    }

    /// Joins the representation of each overridden method across a hierarchy.
    /// Demotion is monotone, so repeating this to a fixed point terminates.
    pub(super) fn unify_virtual_reprs(&mut self) {
        // Build parent -> direct children once in O(C) so each (root, slot)
        // walks only its own subtree rather than scanning every class pair.
        let mut children: HashMap<String, Vec<String>> = HashMap::default();
        for name in &self.a.class_order {
            if let Some(base) = self.a.classes.get(name).and_then(|c| c.base.as_ref()) {
                children.entry(base.clone()).or_default().push(name.clone());
            }
        }
        let mut work: Vec<(String, VSlot)> = Vec::new();
        for name in &self.a.class_order {
            let c = &self.a.classes[name];
            if !c.polymorphic {
                continue;
            }
            let base_vslots = c.base.as_ref().and_then(|b| self.a.classes.get(b)).map(|b| &b.vslots);
            for slot in &c.vslots {
                // Only process from the highest polymorphic class in the chain
                // that owns this slot; every descendant is covered by that walk.
                if base_vslots.is_some_and(|bv| bv.contains(slot)) {
                    continue;
                }
                work.push((name.clone(), slot.clone()));
            }
        }
        let mut stack: Vec<String> = Vec::new();
        let mut holders: Vec<String> = Vec::new();
        let mut params: Vec<Repr> = Vec::new();
        for (root, slot) in work {
            let mut ret = Repr::Int;
            params.clear();
            holders.clear();
            // Include any ancestors above `root` that carry a signature for `slot`.
            let mut anc = self.a.classes.get(&root).and_then(|c| c.base.clone());
            while let Some(a) = anc {
                if let Some(sig) = self.a.slot_sig(&a, &slot) {
                    ret = ret.join(sig.ret_repr);
                    if params.len() < sig.param_repr.len() {
                        params.resize(sig.param_repr.len(), Repr::Int);
                    }
                    for (i, r) in sig.param_repr.iter().enumerate() {
                        params[i] = params[i].join(*r);
                    }
                    holders.push(a.clone());
                }
                anc = self.a.classes.get(&a).and_then(|c| c.base.clone());
            }
            // Walk `root` and all its descendants.
            stack.clear();
            stack.push(root);
            while let Some(cur) = stack.pop() {
                if let Some(sig) = self.a.slot_sig(&cur, &slot) {
                    ret = ret.join(sig.ret_repr);
                    if params.len() < sig.param_repr.len() {
                        params.resize(sig.param_repr.len(), Repr::Int);
                    }
                    for (i, r) in sig.param_repr.iter().enumerate() {
                        params[i] = params[i].join(*r);
                    }
                    holders.push(cur.clone());
                }
                if let Some(kids) = children.get(&cur) {
                    for k in kids {
                        stack.push(k.clone());
                    }
                }
            }
            for h in &holders {
                let Some(sig) = self.a.classes.get_mut(h).and_then(|c| match &slot {
                    VSlot::Method(n) => c.methods.get_mut(n),
                    VSlot::Get(n) => c.getters.get_mut(n),
                    VSlot::Set(n) => c.setters.get_mut(n),
                }) else {
                    continue;
                };
                if sig.ret_repr != ret {
                    sig.ret_repr = ret;
                    self.changed = true;
                }
                for (i, r) in sig.param_repr.iter_mut().enumerate() {
                    if let Some(j) = params.get(i)
                        && *r != *j
                    {
                        *r = *j;
                        self.changed = true;
                    }
                }
            }
        }
    }

    /// Every copy of one body's signature agrees on how a `number` crosses it.
    ///
    /// A class's tables hold what it inherits as copies of the declaring
    /// class's signatures, and a widening is written to whichever copy was
    /// looked up: a call through a subclass reaches the subclass's, and the
    /// body is built from the declaring class's. `unify_virtual_reprs` joins
    /// the ones a vtable slot names; this joins everything by the body it
    /// names, which is what a private method and any other direct call need.
    /// Without it `this.#write(flag, cb)` passed `flag` as an integer to a
    /// body that took a double, and `cb` arrived in the wrong register.
    pub(super) fn unify_body_reprs(&mut self) {
        let mut joined: HashMap<String, (Repr, Vec<Repr>)> = HashMap::default();
        for c in self.a.classes.values() {
            for sig in c.methods.values().chain(c.getters.values()).chain(c.setters.values()) {
                let e = joined.entry(sig.ll_name.clone()).or_insert((Repr::Int, Vec::new()));
                e.0 = e.0.join(sig.ret_repr);
                if e.1.len() < sig.param_repr.len() {
                    e.1.resize(sig.param_repr.len(), Repr::Int);
                }
                for (i, r) in sig.param_repr.iter().enumerate() {
                    e.1[i] = e.1[i].join(*r);
                }
            }
        }
        for c in self.a.classes.values_mut() {
            for sig in c.methods.values_mut().chain(c.getters.values_mut()).chain(c.setters.values_mut()) {
                let Some((ret, params)) = joined.get(&sig.ll_name) else { continue };
                if sig.ret_repr != *ret {
                    sig.ret_repr = *ret;
                    self.changed = true;
                }
                for (i, r) in sig.param_repr.iter_mut().enumerate() {
                    if let Some(j) = params.get(i)
                        && *r != *j
                    {
                        *r = *j;
                        self.changed = true;
                    }
                }
            }
        }
    }

    /// A base and its subclasses address the same inherited field slots.
    /// Join writes toward the roots, then propagate the joined representation
    /// to every descendant. Two ordered sweeps cover arbitrarily deep trees.
    pub(super) fn unify_class_field_reprs(&mut self) {
        let mut seen = HashSet::default();
        let mut edges = Vec::new();
        for name in &self.a.class_order {
            let mut path = Vec::new();
            let mut current = Some(name.as_str());
            while let Some(name) = current {
                if !seen.insert(name.to_string()) { break; }
                path.push(name.to_string());
                current = self.a.classes.get(name).and_then(|class| class.base.as_deref());
            }
            for child in path.into_iter().rev() {
                if let Some(base) = self.a.classes[&child].base.clone() {
                    edges.push((child, base));
                }
            }
        }
        for (source, target) in edges.iter().rev().map(|(child, base)| (child, base))
            .chain(edges.iter().map(|(child, base)| (base, child)))
        {
            let demote: Vec<usize> = self.a.classes[source].fields.iter()
                .zip(&self.a.classes[target].fields).enumerate()
                .filter_map(|(index, (source, target))| {
                    debug_assert_eq!(source.name, target.name);
                    (source.repr == Repr::F64 && target.repr != Repr::F64
                        && target.ty.inner().is_num()).then_some(index)
                }).collect();
            for index in demote {
                self.a.classes.get_mut(target).unwrap().fields[index].repr = Repr::F64;
                self.changed = true;
            }
        }
        // Instances of one generic class whose layouts agree are read as each
        // other, `Context<E, "/">` handed where `Context<E, string>` is
        // declared, so a field one of them holds as a double every one holds
        // as a double.
        let mut by_generic: HashMap<&str, Vec<String>> = HashMap::default();
        for (name, (generic, _)) in &self.a.class_origin {
            by_generic.entry(generic.as_str()).or_default().push(name.clone());
        }
        for instances in by_generic.into_values() {
            let Some(first) = instances.first() else { continue };
            let Some(len) = self.a.classes.get(first).map(|c| c.fields.len()) else { continue };
            for index in 0..len {
                let wide = instances.iter().any(|k| self.a.classes.get(k).and_then(|c| c.fields.get(index)).is_some_and(|f| f.repr == Repr::F64 && f.ty.inner().is_num()));
                if !wide {
                    continue;
                }
                for k in &instances {
                    let name = self.a.classes.get(first).and_then(|c| c.fields.get(index)).map(|f| f.name.clone());
                    if let Some(f) = self.a.classes.get_mut(k).and_then(|c| c.fields.get_mut(index))
                        && Some(&f.name) == name.as_ref()
                        && f.ty.inner().is_num()
                        && f.repr != Repr::F64
                    {
                        f.repr = Repr::F64;
                        self.changed = true;
                    }
                }
            }
        }
    }

    fn demote_field(&mut self, class: &str, field: &str, r: Repr) {
        if r != Repr::F64 {
            return;
        }
        let Some(ci) = self.a.classes.get_mut(class) else { return };
        if let Some(i) = ci.fields.iter().position(|f| f.name == field) {
            // `inner`, because an optional number is still a number here.
            // `is_num` alone answered false for `n?: number`, so a field
            // declared optional never demoted and a fraction written into one
            // was read back as an integer. See `demote_shape_field`.
            if ci.fields[i].ty.inner().is_num() && ci.fields[i].repr != Repr::F64 {
                ci.fields[i].repr = Repr::F64;
                self.changed = true;
            }
        }
    }

    /// Two object literals written in different places share one layout when
    /// their fields agree, so `{ n: 1 }` and `{ n: 0.5 }` are one set of
    /// offsets and one field representation: the join over every writer.
    fn demote_shape_field(&mut self, shape: u32, field: &str, r: Repr) {
        if r != Repr::F64 {
            return;
        }
        let Some(sh) = self.a.shapes.get_mut(shape as usize) else { return };
        if let Some(f) = sh.fields.iter_mut().find(|f| f.name == field) {
            // `inner`, because an optional number is still a number here: the
            // representation is about the payload and not about whether it is
            // there. `is_num` alone is false for `Opt(Num)`, so a field
            // declared `n?: number` never demoted, and `o.n ?? 0` on a stored
            // `0.5` answered `0` -- the fallback being an integer literal, the
            // join was `Int`, and the truthful reading of the left was lost.
            // Nothing said so: it is a wrong number, not a refusal.
            if f.ty.inner().is_num() && f.repr != Repr::F64 {
                f.repr = Repr::F64;
                self.changed = true;
            }
        }
    }

    fn shape_field_repr(&self, shape: u32, field: &str) -> Repr {
        self.a
            .shapes
            .get(shape as usize)
            .and_then(|sh| sh.field(field))
            .map(|(_, f)| f.repr)
            .unwrap_or(Repr::F64)
    }

    /// The declared representation of one parameter, demoted.
    ///
    /// `demote_var` moves the local the body reads; this moves the slot the
    /// caller writes and the default is stored into. A `function f(n: number =
    /// 0.25)` called as `f()` stored the default into an `i64` parameter and
    /// answered `0`, because nothing carried "this default is a fraction" from
    /// the initializer to the signature. The shape is `demote_ret`'s, one
    /// index along.
    fn demote_param(&mut self, i: usize, r: Repr) {
        if r != Repr::F64 {
            return;
        }
        let slot: Option<&mut Repr> = match self.cur_fn.clone() {
            Some(FnKey::Free(n)) => {
                self.a.fns.get_mut(&n).and_then(|f| f.param_repr.get_mut(i))
            }
            Some(FnKey::Method(c, m)) => {
                let getter = m.strip_prefix("$get.").map(str::to_string);
                let setter = m.strip_prefix("$set.").map(str::to_string);
                match getter.or(setter.clone()) {
                    Some(pk) => self
                        .a
                        .classes
                        .get_mut(&c)
                        .and_then(|ci| if setter.is_some() {
                            ci.setters.get_mut(&pk)
                        } else {
                            ci.getters.get_mut(&pk)
                        })
                        .and_then(|f| f.param_repr.get_mut(i)),
                    None => self
                        .a
                        .classes
                        .get_mut(&c)
                        .and_then(|ci| ci.methods.get_mut(&m))
                        .and_then(|f| f.param_repr.get_mut(i)),
                }
            }
            _ => None,
        };
        if let Some(slot) = slot
            && *slot != Repr::F64
        {
            *slot = Repr::F64;
            self.changed = true;
        }
    }

    fn demote_ret(&mut self, r: Repr) {
        if r != Repr::F64 {
            return;
        }
        if let Some(FnKey::Lambda(n)) = self.cur_fn.clone()
            && let Some(l) = self.lam_mut(n)
            && l.ret.is_num() && l.nat_ret != Repr::F64
        {
            l.nat_ret = Repr::F64;
            self.changed = true;
        }
        let (ret, repr): (&Ty, &mut Repr) = match self.cur_fn.clone() {
            Some(FnKey::Free(n)) => match self.a.fns.get_mut(&n) {
                Some(f) => (&f.ret, &mut f.ret_repr),
                None => return,
            },
            Some(FnKey::Method(c, m)) => {
                let getter = m.strip_prefix("$get.").map(str::to_string);
                let setter = m.strip_prefix("$set.").map(str::to_string);
                let found = match (&getter, &setter) {
                    (Some(p), _) => self.a.classes.get_mut(&c).and_then(|ci| ci.getters.get_mut(p)),
                    (_, Some(p)) => self.a.classes.get_mut(&c).and_then(|ci| ci.setters.get_mut(p)),
                    _ => self.a.classes.get_mut(&c).and_then(|ci| ci.methods.get_mut(&m)),
                };
                match found {
                    Some(f) => (&f.ret, &mut f.ret_repr),
                    None => return,
                }
            }
            Some(FnKey::Lambda(n)) => match self.lam_mut(n) {
                Some(l) => (&l.ret, &mut l.ret_repr),
                None => return,
            },
            _ => return,
        };
        if ret.is_num() && *repr != Repr::F64 {
            *repr = Repr::F64;
            self.changed = true;
        }
    }

    fn rp_stmt(&mut self, stmt: &'a Statement<'a>) {
        match stmt {
            Statement::FunctionDeclaration(f) => self.rp_function(f),
            Statement::VariableDeclaration(decl) => self.rp_var_decl(decl),
            Statement::ExpressionStatement(e) => {
                self.rp_blind(&e.expression);
            }
            Statement::ReturnStatement(r) => {
                if let Some(e) = &r.argument {
                    let rr = self.rp_expr(e);
                    self.demote_ret(rr);
                }
            }
            Statement::BlockStatement(b) => {
                for s in &b.body {
                    self.rp_stmt(s);
                }
            }
            Statement::IfStatement(s) => {
                self.rp_expr(&s.test);
                self.rp_stmt(&s.consequent);
                if let Some(a) = &s.alternate {
                    self.rp_stmt(a);
                }
            }
            Statement::WhileStatement(s) => {
                self.rp_expr(&s.test);
                self.rp_stmt(&s.body);
            }
            Statement::DoWhileStatement(s) => {
                self.rp_stmt(&s.body);
                self.rp_expr(&s.test);
            }
            Statement::ForStatement(s) => {
                match &s.init {
                    Some(ForStatementInit::VariableDeclaration(d)) => self.rp_var_decl(d),
                    Some(other) => {
                        if let Some(e) = other.as_expression() {
                            self.rp_expr(e);
                        }
                    }
                    None => {}
                }
                if let Some(t) = &s.test {
                    self.rp_expr(t);
                }
                self.rp_stmt(&s.body);
                if let Some(u) = &s.update {
                    self.rp_expr(u);
                }
            }
            Statement::SwitchStatement(s) => {
                self.rp_expr(&s.discriminant);
                for case in &s.cases {
                    if let Some(t) = &case.test {
                        self.rp_expr(t);
                    }
                    for st in &case.consequent {
                        self.rp_stmt(st);
                    }
                }
            }
            Statement::LabeledStatement(l) => self.rp_stmt(&l.body),
            Statement::ThrowStatement(t) => {
                self.rp_expr(&t.argument);
            }
            Statement::TryStatement(t) => {
                for s in &t.block.body {
                    self.rp_stmt(s);
                }
                if let Some(h) = &t.handler {
                    for s in &h.body.body {
                        self.rp_stmt(s);
                    }
                }
                if let Some(f) = &t.finalizer {
                    for s in &f.body {
                        self.rp_stmt(s);
                    }
                }
            }
            Statement::ForOfStatement(s) => {
                let arr_ty = self.ty_at_opt(s.right.node_id());
                // A table is walked in place, whether the loop names it or
                // `keys()`, `values()` or `entries()` of it, so no snapshot is
                // built and nothing is demoted for one; what the loop binds is
                // the double the table holds, which `bound_f64` says. The
                // predicate is the builder's, so the two cannot disagree
                // about which loops those are.
                let table = (!s.r#await)
                    .then(|| crate::api::map::walked(&s.right))
                    .flatten()
                    .map(|(t, _)| t)
                    .filter(|t| Self::is_table(self.ty_at_opt(t.node_id()).as_ref()));
                let walked = table.is_some() || (!s.r#await && Self::is_table(arr_ty.as_ref()));
                match table {
                    Some(t) => self.rp_expr(t),
                    None => self.rp_expr(&s.right),
                };
                // Iterating an iterator or an async generator walks the dense
                // snapshot the runtime builds, and the runtime writes numbers
                // as doubles.
                if let Some(t) = arr_ty.clone()
                    && !walked
                {
                    self.demote_for_snapshot(&t);
                }
                let bound_f64 = walked || match &arr_ty {
                    Some(Ty::Array(e))
                    | Some(Ty::Gen(e, ..))
                    | Some(Ty::AsyncGen(e))
                    | Some(Ty::ReadableStream(e)) => e.is_num() && self.elem_r(e) == Repr::F64,
                    // An iterator's element is read as a double whatever the
                    // fixpoint settled on, a cursor's current word being the
                    // runtime's; the binding has to be one too, or `1.5` out
                    // of `m.values()` bound an integer and read `1`.
                    Some(Ty::Iter(e)) => e.is_num(),
                    // A float width reads back as a double, so the variable it
                    // binds is one whatever the whole program settled on for a
                    // `number` element elsewhere. Without this the loop
                    // truncated every element it walked.
                    Some(Ty::TypedArray(p)) => p.repr() == Repr::F64,
                    Some(Ty::Shape(_) | Ty::Iface(_)) => true,
                    _ => false,
                };
                if let ForStatementLeft::VariableDeclaration(d) = &s.left {
                    // The element the loop binds, walked the same way a
                    // declaration's initialiser is: `for (const [q, r] of
                    // pairs)` binds two names by position and demoting only a
                    // plain identifier truncated both.
                    let elem = crate::api::elem_of(arr_ty.as_ref().unwrap_or(&Ty::Void));
                    let src = (!matches!(elem, Ty::Void)).then_some(elem);
                    // `bound_f64` is the whole-element question the loop
                    // already asked. A pattern reads *into* the element, so
                    // where that says nothing the width is the position's.
                    let r = if bound_f64 { Repr::F64 } else { Repr::Int };
                    self.demote_pattern(&d.declarations[0].id, src.as_ref(), r);
                }
                self.rp_stmt(&s.body);
            }
            Statement::ForInStatement(s) => {
                self.rp_expr(&s.right);
                self.rp_stmt(&s.body);
            }
            _ => {}
        }
    }

    fn rp_var_decl(&mut self, decl: &'a VariableDeclaration<'a>) {
        for d in &decl.declarations {
            let Some(init) = &d.init else { continue };
            let blind = match &d.id {
                BindingPattern::BindingIdentifier(id) => self.binding_sym(id).is_some_and(|s| self.blind_binding(s)),
                _ => false,
            };
            let r = self.rp_operand(init, blind);
            match &d.id {
                BindingPattern::BindingIdentifier(id) => {
                    if self.ty_at_opt(init.node_id()).is_some_and(|t| *t.inner() == Ty::Unknown)
                        && let Some(declared) = self.binding_sym(id).and_then(|s| self.var_ty_of(s).cloned())
                    {
                        self.demote_for_read(&declared);
                    }
                    if let Some(s) = self.binding_sym(id)
                        && self.var_ty_of(s).is_some_and(|t| t.is_num()) && r == Repr::F64
                    {
                        self.demote_var(s);
                    }
                }
                // `const { x, y } = p` binds each name to a field, so each
                // takes that field's representation and not the pattern's.
                //
                // This arm did not exist: the loop matched a plain identifier
                // and skipped everything else, so a destructured name kept the
                // default `Int` and every fraction read out of one was
                // truncated. `const { x, y } = new Vector2(0.5, 1.5)` answered
                // `0 1`, in a class, in an object literal and in a function
                // alike, and nothing said so. It hid because the obvious test
                // of it uses whole numbers.
                other => {
                    let src = self.ty_at_opt(init.node_id());
                    self.demote_pattern(other, src.as_ref(), r);
                }
            }
        }
    }

    /// Every name a pattern binds, demoted where what it is bound to is a
    /// double.
    ///
    /// One walk rather than an arm per shape, because a pattern nests: the
    /// `[n, o]` inside `const [m, [n, o]] = ...` is the same question one
    /// level down, and two flat arms answered it for the outer names and left
    /// the inner ones at the default. The default is the integer, so what that
    /// produced was `9 10` where the program wrote `9.25` and `10.125`.
    ///
    /// It is also why `for (const [q, r] of pairs)` was wrong: the loop
    /// demoted a plain identifier and nothing else.
    fn demote_pattern(&mut self, pat: &'a BindingPattern<'a>, src: Option<&Ty>, r: Repr) {
        match pat {
            BindingPattern::BindingIdentifier(id) => {
                if r != Repr::F64 {
                    return;
                }
                let Some(s) = self.binding_sym(id) else { return };
                if self.var_ty_of(s).is_some_and(|t| t.inner().is_num()) {
                    self.demote_var(s);
                }
            }
            BindingPattern::ArrayPattern(ap) => {
                for (i, el) in ap.elements.iter().enumerate() {
                    let Some(el) = el else { continue };
                    let sub = self.element_ty(src, i);
                    self.demote_pattern(el, sub.as_ref(), self.element_repr(src, i));
                }
                // A rest element binds an array rather than a number and has
                // no width of its own to get wrong.
            }
            BindingPattern::ObjectPattern(o) => {
                for prop in &o.properties {
                    let Some(name) = crate::infer::field_name(&prop.key) else { continue };
                    let sub = self.member_ty(src, &name);
                    let r = self.member_repr(src, &name);
                    self.demote_pattern(&prop.value, sub.as_ref(), r);
                }
            }
            // A default is the same name with a fall-back beside it, so what
            // it binds is decided the same way.
            BindingPattern::AssignmentPattern(ap) => {
                self.demote_pattern(&ap.left, src, r)
            }
        }
    }

    /// The type at position `i` of a tuple, or of every element of an array.
    fn element_ty(&self, src: Option<&Ty>, i: usize) -> Option<Ty> {
        match src.map(Ty::inner) {
            Some(Ty::Tuple(items)) => items.get(i).cloned(),
            Some(Ty::Array(e)) => Some((**e).clone()),
            _ => None,
        }
    }

    /// The type of one property, for the same walk one shape along.
    fn member_ty(&self, obj: Option<&Ty>, prop: &str) -> Option<Ty> {
        match obj.map(Ty::inner) {
            Some(t @ (Ty::Class(_) | Ty::Shape(_))) => {
                self.a.declared_field(t, prop).map(|f| f.ty.clone())
            }
            Some(Ty::Dict(v)) => Some((**v).clone()),
            _ => None,
        }
    }

    /// What reading position `i` out of this value answers as.
    ///
    /// `F64` where the type does not say, for the reason `member_repr` gives:
    /// an integer held as a double is slower and right, and a double held as
    /// an integer is a wrong number.
    fn element_repr(&self, src: Option<&Ty>, i: usize) -> Repr {
        match src.map(Ty::inner) {
            Some(Ty::Tuple(items)) => self
                .a
                .tuple_shape
                .get(items.as_slice())
                .and_then(|sh| self.a.shapes.get(*sh as usize))
                .and_then(|sh| sh.fields.get(i))
                .map_or(Repr::F64, |f| f.repr),
            // Every element of an array is the same width, and that width is
            // the fixpoint's own answer for the element type rather than a
            // second opinion here.
            Some(Ty::Array(e)) if e.is_num() => self.a.elem_repr(e),
            _ => Repr::F64,
        }
    }

    /// What reading `prop` off a value of this type answers as.
    ///
    /// `F64` where the type does not say, which is the safe direction: an
    /// integer held as a double is slower and right, a double held as an
    /// integer is a wrong number.
    fn member_repr(&self, obj: Option<&Ty>, prop: &str) -> Repr {
        match obj.map(Ty::inner) {
            Some(Ty::Class(c)) => self
                .a
                .classes
                .get(c)
                .and_then(|ci| ci.field(prop))
                .map_or(Repr::F64, |(_, f)| f.repr),
            Some(Ty::Shape(i)) => self.shape_field_repr(*i, prop),
            _ => Repr::F64,
        }
    }

    /// Representation of an expression under the current assumptions.
    fn rp_expr(&mut self, e: &'a Expression<'a>) -> Repr {
        let id = e.node_id();
        let blind = std::mem::take(&mut self.blind);
        let mut r = self.rp_expr_inner(e, blind);
        if r == Repr::Int && self.from_tagged(e) {
            r = Repr::F64;
        }
        self.set_repr(id, r)
    }

    /// `rp_expr` for an operand whose consumer answers the same for `-0` as
    /// for `0`.
    fn rp_blind(&mut self, e: &'a Expression<'a>) -> Repr {
        self.blind = true;
        self.rp_expr(e)
    }

    fn rp_operand(&mut self, e: &'a Expression<'a>, blind: bool) -> Repr {
        self.blind = blind;
        self.rp_expr(e)
    }

    /// `+`, `-`, `*` and `%` over numbers. Each can answer `-0` from operands
    /// that are not, which an integer cannot hold, so each is an integer only
    /// where the negative zero cannot arise or where its consumer is blind to
    /// it. A sum is blind to one side's sign when the other side is an
    /// integer, `x + -0` being `x` for every `x` but `-0`, and likewise the
    /// right of a difference; so the side that may answer `-0` is read after
    /// the one that decides whether it matters.
    fn rp_arith(&mut self, b: &'a BinaryExpression<'a>, blind: bool) -> Repr {
        use BinaryOperator as B;
        let string = |t: Option<Ty>| t.is_some_and(|t| matches!(t.inner(), Ty::Str | Ty::StrLit(_)));
        let concatenation = b.operator == B::Addition
            && (string(self.ty_at_opt(b.left.node_id())) || string(self.ty_at_opt(b.right.node_id())));
        match b.operator {
            // A number joined to a string is written out, as `"0"` either way.
            B::Addition | B::Subtraction if blind || concatenation => {
                let l = self.rp_blind(&b.left);
                let r = self.rp_blind(&b.right);
                l.join(r)
            }
            B::Addition if signs_zero(&b.left) && !signs_zero(&b.right) => {
                let r = self.rp_expr(&b.right);
                let l = self.rp_operand(&b.left, r == Repr::Int);
                l.join(r)
            }
            B::Addition | B::Subtraction => {
                let l = self.rp_expr(&b.left);
                let r = self.rp_operand(&b.right, l == Repr::Int);
                l.join(r)
            }
            // `0 * -1` is `-0`, which a positive factor or a square cannot
            // answer from operands that are not.
            B::Multiplication => {
                let l = self.rp_operand(&b.left, blind);
                let r = self.rp_operand(&b.right, blind);
                let unsigned = blind
                    || [&b.left, &b.right].into_iter().any(|e| self.int_constant(e).is_some_and(|c| c > 0))
                    || same_binding(&b.left, &b.right);
                if unsigned { l.join(r) } else { Repr::F64 }
            }
            // A zero divisor answers `NaN`, and `-1` is the divisor `srem`
            // overflows on. Past those the remainder of two integers is one,
            // but for `-3 % 3`, which is `-0`.
            B::Remainder => {
                let l = self.rp_operand(&b.left, blind);
                let r = self.rp_expr(&b.right);
                let divisor = self.int_constant(&b.right).is_some_and(|d| d != 0 && d != -1);
                if blind && divisor { l.join(r) } else { Repr::F64 }
            }
            _ => unreachable!("rp_arith is only asked for arithmetic"),
        }
    }

    pub(super) fn begin_repr_round(&mut self) {
        self.blind_reads.clear();
        self.assumed_blind.clear();
    }

    /// Whether a number bound here may lose the sign of a zero, which it may
    /// until a read of it shows otherwise. Only a `let` or `const` of one
    /// name: a parameter holds what its callers pass, and an export has
    /// readers this file cannot see.
    fn blind_binding(&mut self, sym: SymbolId) -> bool {
        if self.sign_read.contains(&sym) || !self.var_ty_of(sym).is_some_and(|t| t.is_num()) {
            return false;
        }
        if self.assumed_blind.contains_key(&sym) {
            return true;
        }
        let sem = self.sem();
        let Some(local) = sym.index().checked_sub(self.graph.unit(self.file).sym_base) else { return false };
        if local >= sem.scoping().symbols_len() {
            return false;
        }
        let nodes = sem.nodes();
        let declared = sem.scoping().symbol_declaration(SymbolId::from_usize(local));
        let AstKind::VariableDeclarator(d) = nodes.kind(declared) else { return false };
        if !matches!(d.id, BindingPattern::BindingIdentifier(_))
            || matches!(nodes.parent_kind(nodes.parent_id(declared)), AstKind::ExportNamedDeclaration(_))
        {
            return false;
        }
        self.assumed_blind.insert(sym, self.file);
        true
    }

    fn read_binding(&mut self, id: &IdentifierReference<'a>, sym: SymbolId, blind: bool) {
        let Some(rid) = id.reference_id.get() else { return };
        if blind {
            self.blind_reads.insert((self.file, rid));
        } else if self.sign_read.insert(sym) && self.assumed_blind.contains_key(&sym) {
            self.changed = true;
        }
    }

    /// Holds every binding this round took to be blind to the sign of zero
    /// to every read of it having been blind, which is what catches a read
    /// no walk reached.
    pub(super) fn verify_blind_bindings(&mut self) {
        let assumed: Vec<(SymbolId, FileId)> = self.assumed_blind.iter().map(|(s, f)| (*s, *f)).collect();
        for (sym, file) in assumed {
            if self.sign_read.contains(&sym) {
                continue;
            }
            let unit = self.graph.unit(file);
            let local = SymbolId::from_usize(sym.index() - unit.sym_base);
            let scoping = unit.semantic.scoping();
            let seen = scoping.get_resolved_reference_ids(local).iter().all(|&r| {
                !scoping.get_reference(r).flags().is_read() || self.blind_reads.contains(&(file, r))
            });
            if !seen {
                self.sign_read.insert(sym);
                self.changed = true;
            }
        }
    }

    /// The integer an expression always is: a literal, a negated one, or a
    /// `const` bound to either.
    fn int_constant(&self, e: &'a Expression<'a>) -> Option<i64> {
        let literal = |e: &Expression<'_>| match e.without_parentheses() {
            Expression::NumericLiteral(n) if is_integral(n.value) => Some(n.value as i64),
            Expression::UnaryExpression(u) if u.operator == UnaryOperator::UnaryNegation => match u.argument.without_parentheses() {
                Expression::NumericLiteral(n) if is_integral(n.value) => Some(-(n.value as i64)),
                _ => None,
            },
            _ => None,
        };
        let named = |id: &IdentifierReference<'a>| literal(self.const_declarator(id)?.init.as_ref()?);
        match e.without_parentheses() {
            Expression::Identifier(id) => named(id),
            Expression::UnaryExpression(u) if u.operator == UnaryOperator::UnaryNegation => match u.argument.without_parentheses() {
                Expression::Identifier(id) => named(id)?.checked_neg(),
                _ => literal(e),
            },
            e => literal(e),
        }
    }

    /// An integer constant a double holds exactly.
    fn exact_constant(&self, e: &'a Expression<'a>) -> bool {
        self.int_constant(e).is_some_and(|n| n.unsigned_abs() <= 1 << 53)
    }

    /// Whether this expression reads a `number` out of a tagged value.
    ///
    /// A narrowing moves nothing: the cell holds all sixty-four bits and the
    /// tag says which member is in it, not how wide it is. So a `number` that
    /// came out of one is a double, and holding it as an integer truncates,
    /// which is a wrong answer rather than a slow one. Everything a sum is
    /// filled from is outside this pass's reach — `JSON.parse` is the first
    /// and a configuration file the next — so there is nothing here to demote
    /// from instead.
    fn from_tagged(&self, e: &'a Expression<'a>) -> bool {
        let tagged =
            |t: Option<&Ty>| matches!(t.map(Ty::inner), Some(Ty::Sum(_) | Ty::Unknown));
        match e {
            Expression::Identifier(id) => {
                self.sym_of(id).is_some_and(|s| tagged(self.var_ty_of(s)))
            }
            Expression::ComputedMemberExpression(m) => {
                match self.ty_at_opt(m.object.node_id()).as_ref().map(|t| t.inner()) {
                    Some(Ty::Array(el) | Ty::Dict(el)) => tagged(Some(el)),
                    Some(Ty::Map(_, v)) => tagged(Some(v)),
                    _ => false,
                }
            }
            Expression::StaticMemberExpression(m) => {
                let prop = m.property.name.as_str();
                match self.ty_at_opt(m.object.node_id()).map(|t| t.inner().clone()) {
                    Some(Ty::Shape(i)) => self
                        .a
                        .shapes
                        .get(i as usize)
                        .and_then(|sh| sh.fields.iter().find(|f| f.name == prop))
                        .is_some_and(|f| tagged(Some(&f.ty))),
                    Some(Ty::Class(c)) => self
                        .a
                        .classes
                        .get(&c)
                        .and_then(|ci| ci.field(prop))
                        .is_some_and(|(_, f)| tagged(Some(&f.ty))),
                    _ => false,
                }
            }
            Expression::ParenthesizedExpression(p) => self.from_tagged(&p.expression),
            Expression::TSNonNullExpression(p) => self.from_tagged(&p.expression),
            Expression::TSAsExpression(a) => self.from_tagged(&a.expression),
            Expression::TSSatisfiesExpression(a) => self.from_tagged(&a.expression),
            _ => false,
        }
    }

    fn rp_expr_inner(&mut self, e: &'a Expression<'a>, blind: bool) -> Repr {
        use BinaryOperator as B;
        match e {
            Expression::NumericLiteral(n) => {
                if is_integral(n.value) { Repr::Int } else { Repr::F64 }
            }
            Expression::Identifier(id) => match self.sym_of(id) {
                Some(s) => {
                    self.read_binding(id, s, blind);
                    if self.var_ty_of(s).is_none() {
                        self.function_read_as_value(id);
                    }
                    self.var_r(s)
                }
                None => Repr::F64,
            },
            Expression::ParenthesizedExpression(p) => self.rp_operand(&p.expression, blind),
            // What an assertion strips may be there after all: an absent
            // number is `NaN`, which no integer holds, so the value is a
            // double however the present one would have been kept.
            Expression::TSNonNullExpression(p) => {
                let r = self.rp_operand(&p.expression, blind);
                if self.ty_at_opt(p.expression.node_id()).is_some_and(|t| t.is_opt()) { Repr::F64 } else { r }
            }
            Expression::TSAsExpression(a) => {
                if let Some(got) = self.ty_at_opt(a.expression.node_id())
                    && let Some(want) = self.ty_at_opt(e.node_id())
                {
                    if *got.inner() == Ty::Unknown {
                        self.demote_for_read(&want);
                    } else {
                        self.demote_for_assertion(&got, &want);
                    }
                }
                let r = self.rp_operand(&a.expression, blind);
                let stripped = self.ty_at_opt(a.expression.node_id()).is_some_and(|t| t.is_opt())
                    && self.ty_at_opt(e.node_id()).is_some_and(|t| !t.is_opt());
                if stripped { Repr::F64 } else { r }
            }
            Expression::TSSatisfiesExpression(a) => self.rp_operand(&a.expression, blind),
            // A substitution is a string, and `-0` and `0` are both `"0"`.
            Expression::TemplateLiteral(t) => {
                for x in &t.expressions {
                    self.rp_blind(x);
                }
                Repr::F64
            }
            Expression::SequenceExpression(sq) => {
                let mut r = Repr::F64;
                for e in &sq.expressions {
                    r = self.rp_expr(e);
                }
                r
            }
            Expression::TaggedTemplateExpression(t) => {
                let key = match &t.tag {
                    Expression::Identifier(id) => self.fn_key(id.name.as_str()).cloned(),
                    _ => None,
                };
                let sig = key.map(|k| self.a.fns[&k].clone());
                let fixed = match &sig {
                    Some(s) if s.rest => s.params.len() - 1,
                    Some(s) => s.params.len(),
                    None => 0,
                };
                for (i, e) in t.quasi.expressions.iter().enumerate() {
                    let r = self.rp_expr(e);
                    // The strings are argument zero, so value `i` is
                    // parameter `i + 1`.
                    if let Some(s) = &sig
                        && r == Repr::F64 && i + 1 < fixed && s.param_repr[i + 1] != Repr::F64
                    {
                        let k = s.ll_name.trim_start_matches("@ts.").to_string();
                        if let Some(f) = self.a.fns.get_mut(&k) {
                            f.param_repr[i + 1] = Repr::F64;
                            self.changed = true;
                        }
                    }
                }
                sig.map(|s| s.ret_repr).unwrap_or(Repr::F64)
            }
            Expression::PrivateInExpression(p) => {
                self.rp_expr(&p.right);
                Repr::Int
            }
            Expression::PrivateFieldExpression(p) => {
                let obj_ty = self.repr_receiver(p.object.node_id());
                self.rp_expr(&p.object);
                let name = format!("#{}", p.field.name);
                match obj_ty {
                    Some(Ty::Class(c)) => self
                        .a
                        .classes
                        .get(&c)
                        .and_then(|ci| ci.field(&name))
                        .map(|(_, f)| f.repr)
                        .unwrap_or(Repr::F64),
                    _ => Repr::F64,
                }
            }
            Expression::UnaryExpression(u) => {
                // Truthiness and `ToInt32` both take `-0` to what they take
                // `0` to, and a sign flipped where nothing sees it is unseen.
                let a = match u.operator {
                    UnaryOperator::LogicalNot | UnaryOperator::BitwiseNot => self.rp_blind(&u.argument),
                    UnaryOperator::UnaryNegation | UnaryOperator::UnaryPlus => self.rp_operand(&u.argument, blind),
                    _ => self.rp_expr(&u.argument),
                };
                match u.operator {
                    // `-0` is a distinct double but not a distinct integer, so
                    // negation stays in floating point to preserve the sign of
                    // zero. Negation is rare in hot loops; addition and
                    // multiplication, which are not, keep their integer form.
                    //
                    // A written-out negative integer is the exception, because
                    // there is nothing to preserve: `-2` is an integer and
                    // `-0` is the only literal this excludes. It earns the
                    // exception because `a.indexOf(-2)` otherwise demotes
                    // every array element in the program.
                    UnaryOperator::UnaryNegation => match &u.argument {
                        Expression::NumericLiteral(n)
                            if n.value != 0.0 && is_integral(n.value) =>
                        {
                            Repr::Int
                        }
                        _ if blind => a,
                        _ => Repr::F64,
                    },
                    UnaryOperator::UnaryPlus => a,
                    UnaryOperator::BitwiseNot => Repr::Int,
                    _ => Repr::F64,
                }
            }
            Expression::BinaryExpression(b) => match b.operator {
                B::Addition | B::Subtraction | B::Multiplication | B::Remainder => self.rp_arith(b, blind),
                // Each answers the same for `-0` as for `0`: the comparisons
                // because the two are equal, the bitwise operators because
                // both truncate to the integer zero.
                B::LessThan | B::LessEqualThan | B::GreaterThan | B::GreaterEqualThan | B::Equality
                | B::StrictEquality | B::Inequality | B::StrictInequality => {
                    let l = self.rp_blind(&b.left);
                    let r = self.rp_blind(&b.right);
                    // A constant beside a double compares as a double, one
                    // `fcmp`, where `-LIMIT` made an integer by being blind
                    // would have the double bounded to an integer instead.
                    if l == Repr::Int && r == Repr::F64 && self.exact_constant(&b.left) {
                        self.rp_expr(&b.left);
                    } else if r == Repr::Int && l == Repr::F64 && self.exact_constant(&b.right) {
                        self.rp_expr(&b.right);
                    }
                    Repr::F64
                }
                B::BitwiseAnd | B::BitwiseOR | B::BitwiseXOR | B::ShiftLeft | B::ShiftRight
                | B::ShiftRightZeroFill => {
                    self.rp_blind(&b.left);
                    self.rp_blind(&b.right);
                    Repr::Int
                }
                _ => {
                    self.rp_expr(&b.left);
                    self.rp_expr(&b.right);
                    Repr::F64
                }
            },
            // Either side may be the answer, and the left is also a test,
            // which is truthiness and blind to the sign of zero.
            Expression::LogicalExpression(l) => {
                let a = self.rp_operand(&l.left, blind);
                let b = self.rp_operand(&l.right, blind);
                a.join(b)
            }
            Expression::ConditionalExpression(c) => {
                self.rp_blind(&c.test);
                let a = self.rp_operand(&c.consequent, blind);
                let b = self.rp_operand(&c.alternate, blind);
                a.join(b)
            }
            Expression::AssignmentExpression(a)
                if matches!(&a.left, AssignmentTarget::ArrayAssignmentTarget(_) | AssignmentTarget::ObjectAssignmentTarget(_)) =>
            {
                self.rp_pattern_assign(a);
                Repr::F64
            }
            Expression::AssignmentExpression(a) => {
                // The index a store is made through is an expression like any
                // other and was never read here, so it kept the integer every
                // slot starts at: `r[1.5] = v` stored under `1`.
                if let AssignmentTarget::ComputedMemberExpression(m) = &a.left {
                    self.rp_expr(&m.object);
                    self.rp_expr(&m.expression);
                }
                let target_repr = self.target_repr(&a.left);
                // What is stored in a binding every read of which is blind to
                // the sign of zero may lose it, when the assignment's own
                // value is also going nowhere that sees it.
                let stored_blind = match &a.left {
                    AssignmentTarget::AssignmentTargetIdentifier(id) => match self.sym_of(id) {
                        Some(s) => {
                            if a.operator != AssignmentOperator::Assign {
                                self.read_binding(id, s, blind);
                            }
                            blind && self.blind_binding(s)
                        }
                        None => false,
                    },
                    _ => false,
                };
                // An integer target has no `-0`, so adding one to it or
                // taking one from it changes nothing.
                let sum = matches!(a.operator, AssignmentOperator::Addition | AssignmentOperator::Subtraction);
                let rhs = self.rp_operand(&a.right, stored_blind || sum && target_repr == Repr::Int);
                let remainder = a.operator == AssignmentOperator::Remainder
                    && stored_blind
                    && self.int_constant(&a.right).is_some_and(|d| d != 0 && d != -1);
                let effective = match a.operator {
                    AssignmentOperator::Remainder if remainder => rhs,
                    // Division answers a fraction whatever it was given, and
                    // exponentiation goes through `llvm.pow`, which is a
                    // double either way.
                    AssignmentOperator::Division | AssignmentOperator::Remainder
                    | AssignmentOperator::Exponential => Repr::F64,
                    AssignmentOperator::Multiplication
                        if !stored_blind && !self.int_constant(&a.right).is_some_and(|c| c > 0) =>
                    {
                        Repr::F64
                    }
                    // A bitwise assignment truncates to 32 bits, so its answer
                    // is an integer however the right hand side was held.
                    AssignmentOperator::BitwiseAnd
                    | AssignmentOperator::BitwiseOR
                    | AssignmentOperator::BitwiseXOR
                    | AssignmentOperator::ShiftLeft
                    | AssignmentOperator::ShiftRight
                    | AssignmentOperator::ShiftRightZeroFill => Repr::Int,
                    _ => rhs,
                };
                self.demote_target(&a.left, effective);
                target_repr.join(effective)
            }
            Expression::UpdateExpression(u) => {
                if let SimpleAssignmentTarget::AssignmentTargetIdentifier(id) = &u.argument
                    && let Some(s) = self.sym_of(id)
                {
                    self.read_binding(id, s, blind);
                }
                self.simple_target_repr(&u.argument)
            }
            Expression::CallExpression(c) => {
                self.rp_spreads(&c.arguments);
                let r = self.rp_call(c);
                let t = self.ty_at_opt(e.node_id());
                if t.is_some_and(|t| self.num_array(&t)) && !self.borrows_payload(e) {
                    self.demote_elem();
                }
                // `Array.from(floats, f)` copies the typed array into an
                // array of numbers for `f` to read, whatever `f` answers, and
                // a fraction does not survive an integer payload.
                if let Expression::StaticMemberExpression(m) = &c.callee
                    && m.property.name == "from"
                    && matches!(&m.object, Expression::Identifier(id) if id.name == "Array")
                    && let Some(src) = c.arguments.first().and_then(|a| a.as_expression())
                    && matches!(self.ty_at_opt(src.node_id()).as_ref().map(Ty::inner), Some(Ty::TypedArray(p)) if p.is_float())
                {
                    self.demote_elem();
                }
                r
            }
            Expression::NewExpression(n) => {
                self.rp_spreads(&n.arguments);
                let cname = match &n.callee {
                    Expression::Identifier(id) => {
                        self.class_key(id.name.as_str()).cloned().unwrap_or_default()
                    }
                    Expression::StaticMemberExpression(m) => self
                        .module_of(&m.object)
                        .and_then(|d| match d {
                            Dep::File(f) => self.a.exports[f as usize]
                                .get(m.property.name.as_str())
                                .and_then(|e| e.class.clone()),
                            // An addon's classes are its declaration file's,
                            // which is what `dep_types` answers with.
                            Dep::Napi(_, dts) => self.a.exports[dts as usize]
                                .get(m.property.name.as_str())
                                .and_then(|e| e.class.clone()),
                            Dep::Builtin(_) | Dep::Wasm(_) | Dep::AnyBuiltin => None,
                        })
                        .unwrap_or_default(),
                    _ => String::new(),
                };
                // A generic class has no name of its own, so which one this
                // `new` builds is what the checker wrote down at the node.
                let cname = if self.a.classes.contains_key(&cname) {
                    cname
                } else {
                    match self.ty_at(n.node_id()) {
                        Ty::Class(k) => k,
                        _ => cname,
                    }
                };
                let (ctor_params, ctor_repr, ctor_rest, fixed) = self
                    .a
                    .classes
                    .get(&cname)
                    .map(|c| {
                        let fixed = c.ctor_repr.len().saturating_sub(usize::from(c.ctor_rest));
                        (c.ctor.clone().unwrap_or_default(), c.ctor_repr.clone(), c.ctor_rest, fixed)
                    })
                    .unwrap_or_default();
                self.rp_spreads(&n.arguments);
                for (i, arg) in n.arguments.iter().enumerate() {
                    let Some(e) = arg.as_expression() else { continue };
                    let r = self.rp_parameter_argument(e, i, &ctor_params, ctor_rest);
                    if r == Repr::F64 && i < fixed && ctor_repr[i] != Repr::F64
                        && let Some(c) = self.a.classes.get_mut(&cname)
                    {
                        c.ctor_repr[i] = Repr::F64;
                        self.changed = true;
                    }
                }
                Repr::F64
            }
            Expression::StaticMemberExpression(m) => {
                let prop = m.property.name.as_str().to_string();
                // An enum member is a constant, and the builder emits an
                // integral one as an integer. Answering a double here made
                // every value it reached one: a flag word built from
                // `FlowFlags.Assignment` was a double through every field,
                // parameter and `&` it went through.
                if let Some(e) = self.enum_value(&m.object)
                    && let Some(EnumVal::Num(x)) = self.a.enums.get(&e).and_then(|info| info.value(&prop))
                {
                    return if crate::infer::is_integral(*x) { Repr::Int } else { Repr::F64 };
                }
                self.member_read_as_value(m, &prop);
                if let Some(c) = self.class_value(&m.object) {
                    return self.static_repr(&c, &prop, true);
                }
                if let Some(g) = self.global_name(&m.object)
                    && g == "Math"
                {
                    return Repr::F64;
                }
                if let Some((c, exact)) = self.statics_of(&m.object)
                    && self.a.static_member(&c, &prop).is_some()
                {
                    self.rp_expr(&m.object);
                    return self.static_repr(&c, &prop, exact);
                }
                let obj_ty = self.repr_receiver(m.object.node_id());
                self.rp_expr(&m.object);
                // Only where the type has a length of its own. A class may
                // declare a `length` getter and it is an ordinary member:
                // `Vector2`'s answers `Math.sqrt(x*x + y*y)`, and claiming
                // `Int` for it truncated every magnitude to a whole number
                // while the same getter under any other name was a double.
                // `src/build/member.rs` guards the lowering the same way; this
                // is the half that decides the representation.
                if prop == "length"
                    && matches!(
                        obj_ty,
                        Some(Ty::Str)
                            | Some(Ty::Array(_))
                            | Some(Ty::TypedArray(_))
                            | Some(Ty::MatchResult | Ty::TemplateStrings)
                            | Some(Ty::Tuple(_))
                            | None
                    )
                {
                    return Repr::Int;
                }
                match obj_ty {
                    Some(Ty::Class(c)) => self
                        .a
                        .classes
                        .get(&c)
                        .and_then(|ci| ci.field(&prop))
                        .map(|(_, f)| f.repr)
                        .unwrap_or(Repr::F64),
                    Some(Ty::Shape(i)) => self.shape_field_repr(i, &prop),
                    _ => Repr::F64,
                }
            }
            // A key is a string, and `-0` and `0` are both `"0"`.
            Expression::ComputedMemberExpression(m) => {
                self.rp_expr(&m.object);
                self.rp_blind(&m.expression);
                let t = self.ty_at_opt(e.node_id()).unwrap_or(Ty::Num);
                if t == Ty::Num {
                    let receiver = self.repr_receiver(m.object.node_id());
                    match self.a.index_plan(self.scope, m.expression.node_id()) {
                        Some(IndexKey::Named(name)) => return self.member_repr(receiver.as_ref(), name),
                        Some(IndexKey::Set(names)) => return names.iter().fold(Repr::Int, |repr, name| {
                            repr.join(self.member_repr(receiver.as_ref(), name))
                        }),
                        Some(IndexKey::Fields(_)) | None => {}
                    }
                }
                // A typed array's element comes back in the representation its
                // width reads back as, not the one the whole program settled
                // on for a `number` element: there is no `i64` holding what a
                // `Float64Array` holds. A checked read is a boxed option and
                // is a pointer either way, which is what `elem_r` answers.
                if t == Ty::Num
                    && let Some(Ty::TypedArray(p)) = self.ty_at_opt(m.object.node_id()).as_ref().map(|t| t.inner())
                    {
                        return p.repr();
                    }
                self.elem_r(&t)
            }
            Expression::ChainExpression(ch) => {
                match &ch.expression {
                    ChainElement::CallExpression(c) => {
                        let r = self.rp_call(c);
                        self.set_repr(c.node_id(), r);
                    }
                    ChainElement::TSNonNullExpression(t) => {
                        let r = self.rp_expr(&t.expression);
                        self.set_repr(t.node_id(), r);
                    }
                    ChainElement::StaticMemberExpression(m) => {
                        self.rp_expr(&m.object);
                        self.set_repr(m.node_id(), Repr::F64);
                    }
                    ChainElement::ComputedMemberExpression(m) => {
                        self.rp_expr(&m.object);
                        self.rp_expr(&m.expression);
                        self.set_repr(m.node_id(), Repr::F64);
                    }
                    ChainElement::PrivateFieldExpression(p) => {
                        self.rp_expr(&p.object);
                        self.set_repr(p.node_id(), Repr::F64);
                    }
                }
                Repr::F64
            }
            Expression::AwaitExpression(a) => {
                self.rp_expr(&a.argument);
                Repr::F64
            }
            Expression::YieldExpression(y) => {
                if let Some(a) = &y.argument {
                    let r = self.rp_expr(a);
                    // A delegated `yield*` reads the inner values back out of
                    // a snapshot or a generator, where a number is a double,
                    // and hands them straight on. So the element repr is
                    // settled by what is being delegated to, not by the
                    // subject expression, which is the container.
                    if y.delegate {
                        if let Some(t) = self.ty_at_opt(a.node_id()) {
                            self.demote_for_snapshot(&t);
                            if delegated_elem(&t).is_some_and(|e| e.is_num()) {
                                self.demote_elem();
                            }
                        }
                    } else if r == Repr::F64 {
                        self.demote_elem();
                    }
                }
                Repr::F64
            }
            Expression::ObjectExpression(o) => {
                let shape = match self.ty_at_opt(e.node_id()).as_ref().map(|t| t.inner()) {
                    Some(Ty::Shape(i)) => Some(*i),
                    _ => None,
                };
                for prop in &o.properties {
                    let ObjectPropertyKind::ObjectProperty(pr) = prop else {
                        // A spread's argument is an expression like any
                        // other, and may make a literal of its own, which
                        // is `...(c ? { n } : {})`. A number it hands over as
                        // a double is one here too.
                        let ObjectPropertyKind::SpreadProperty(sp) = prop else { continue };
                        self.rp_expr(&sp.argument);
                        let source = match self.ty_at_opt(sp.argument.node_id()).as_ref().map(|t| t.inner()) {
                            Some(Ty::Shape(i)) => self.a.shapes.get(*i as usize).map(|s| s.fields.clone()),
                            _ => None,
                        };
                        if let (Some(shape), Some(fields)) = (shape, source) {
                            for f in fields {
                                self.demote_shape_field(shape, &f.name, f.repr);
                            }
                        }
                        continue;
                    };
                    let r = self.rp_expr(&pr.value);
                    let (Some(shape), Some(name)) = (shape, prop_name(&pr.key)) else {
                        continue;
                    };
                    self.demote_shape_field(shape, &name, r);
                }
                Repr::F64
            }
            Expression::ArrayExpression(a) => {
                let num_elems = self.arr_elem(e).is_some_and(|el| el.is_num());
                for el in &a.elements {
                    if let ArrayExpressionElement::SpreadElement(sp) = el {
                        let r = self.rp_expr(&sp.argument);
                        let _ = r;
                        // Spreading an array copies its payload, so the two
                        // agree by construction. Everything else is a dense
                        // snapshot the runtime built out of doubles.
                        let src = self.ty_at_opt(sp.argument.node_id());
                        // An integer width's payload widens to an integer, so
                        // it agrees with an integer element the same way an
                        // array's own payload does. A float width does not:
                        // spreading a `Float32Array` into an array of integer
                        // elements truncated every one of them.
                        let from_array = match src.as_ref().map(|t| t.inner()) {
                            Some(Ty::TypedArray(p)) => p.repr() == Repr::Int,
                            Some(Ty::Array(_)) => true,
                            _ => false,
                        };
                        if num_elems && !from_array {
                            self.demote_elem();
                        }
                        if let Some(t) = src {
                            self.demote_for_snapshot(&t);
                        }
                        continue;
                    }
                    if let Some(x) = el.as_expression() {
                        let r = self.rp_expr(x);
                        if num_elems && r == Repr::F64 {
                            self.demote_elem();
                        }
                    }
                }
                Repr::F64
            }
            Expression::ArrowFunctionExpression(f) => {
                let node = e.node_id();
                if let Some(l) = self.lam(node).cloned() {
                    let free = self.elem_cb.contains(&node);
                    self.bind_param_reprs_at(&f.params, &l.params, &l.param_repr, free);
                    let prev = self.cur_fn.replace(FnKey::Lambda(node));
                    match &f.body {
                        ArrowFunctionBody::FunctionBody(b) => {
                            for s in &b.statements {
                                self.rp_stmt(s);
                            }
                        }
                        other => {
                            if let Some(x) = other.as_expression() {
                                let r = self.rp_expr(x);
                                self.demote_ret(r);
                            }
                        }
                    }
                    self.cur_fn = prev;
                }
                Repr::F64
            }
            Expression::FunctionExpression(f) => {
                self.rp_function(f);
                Repr::F64
            }
            _ => Repr::F64,
        }
    }

    fn rp_function(&mut self, f: &'a Function<'a>) {
        let node = f.node_id();
        if let Some(l) = self.lam(node).cloned() {
            let free = self.elem_cb.contains(&node);
            self.bind_param_reprs_at(&f.params, &l.params, &l.param_repr, free);
            let prev = self.cur_fn.replace(FnKey::Lambda(node));
            if let Some(b) = &f.body {
                for s in &b.statements {
                    self.rp_stmt(s);
                }
            }
            self.cur_fn = prev;
        }
    }

    /// Walk a call's arguments without claiming to know what the call returns.
    ///
    /// Every path out of `rp_call` has to do this. A path that returns without
    /// walking leaves the arguments with no recorded representation, and an
    /// absent entry reads back as `Int`: `isNaN(Number("zz"))` then held the
    /// NaN as an integer, which is 0, and answered false.
    fn rp_parameter_argument(&mut self, e: &'a Expression<'a>, index: usize, params: &[Ty], rest: bool) -> Repr {
        let repr = self.rp_expr(e);
        if rest && index >= params.len() - 1 && repr == Repr::F64
            && matches!(params.last(), Some(Ty::Array(elem)) if elem.is_num())
            && self.ty_at_opt(e.node_id()).is_some_and(|ty| ty.is_num())
        {
            self.demote_elem();
        }
        repr
    }

    /// What a call's spread arguments spread, which no path through a call
    /// walks otherwise: `Math.max(...[1.5, 2.5])` had no representation for
    /// either literal and built both as integers. A spread whose numbers are
    /// not an array's lands in an array the call gathers them into, and
    /// nothing proves them integral, so array elements stop being integers.
    fn rp_spreads(&mut self, arguments: &'a [Argument<'a>]) {
        for arg in arguments {
            let Argument::SpreadElement(sp) = arg else { continue };
            self.rp_expr(&sp.argument);
            let integral = match self.ty_at_opt(sp.argument.node_id()).as_ref().map(Ty::inner) {
                Some(Ty::Array(_) | Ty::Tuple(_) | Ty::Arguments | Ty::Str) => true,
                Some(Ty::TypedArray(p)) => !p.is_float(),
                Some(Ty::Set(e) | Ty::Iter(e) | Ty::Gen(e, ..)) => !e.is_num(),
                _ => false,
            };
            if !integral {
                self.demote_elem();
            }
        }
    }

    fn rp_args(&mut self, c: &'a CallExpression<'a>) -> Repr {
        // An immediately-invoked function is a body nothing else reaches:
        // nothing names it, so it is not walked as a declaration, and it is
        // the callee rather than an argument. A `number[]` the runtime fills
        // inside one was a site the fixpoint missed, and `runtime_array`
        // reports one of those as a compile error naming the expression, so
        // `(async () => { await Promise.all([p]); })()` did not build at all.
        //
        // Any other callee that is an expression is walked too: a call whose
        // callee is a call, `offset(0.25)(1)`, had its inner arguments visited
        // by nothing, so `0.25` had no representation and was built as the
        // integer zero. A name and a member are the shapes `rp_call` already
        // read before coming here.
        let callee = c.callee.without_parentheses();
        if !matches!(
            callee,
            Expression::Identifier(_)
                | Expression::StaticMemberExpression(_)
                | Expression::PrivateFieldExpression(_)
                | Expression::Super(_)
        ) {
            self.rp_expr(callee);
        }
        let signature = self.ty_at_opt(c.callee.node_id()).and_then(|ty| match ty.inner() {
            Ty::Fn(sig) => Some((sig.params.clone(), sig.rest)),
            _ => None,
        });
        let dynamic = self.ty_at_opt(c.callee.node_id()).is_some_and(|ty| {
            ty == Ty::Any || matches!(ty.inner(), Ty::Fn(sig) if sig.any)
        });
        for (index, arg) in c.arguments.iter().enumerate() {
            if let Some(e) = arg.as_expression() {
                let repr = if let Some((params, rest)) = &signature {
                    self.rp_parameter_argument(e, index, params, *rest)
                } else { self.rp_expr(e) };
                if dynamic
                    && self.ty_at_opt(e.node_id()).is_some_and(|ty| {
                        matches!(ty.inner(), Ty::Any | Ty::Unknown) || (ty.is_num() && repr == Repr::F64)
                    })
                {
                    self.demote_elem();
                }
            }
        }
        Repr::F64
    }

    fn rp_call(&mut self, c: &'a CallExpression<'a>) -> Repr {
        if self.ty_at_opt(c.callee.node_id()).is_some_and(|ty| ty == Ty::Any) {
            return self.rp_args(c);
        }
        // A C function held in a local, which is what `const addi =
        // functions.addi` makes and what a loop calling one wants: the address
        // is then a register rather than a field the call has to be reloaded
        // from. Its result is held the way the signature says, the same as for
        // the field form below; without this arm the local form was the slower
        // of the two, which is backwards.
        if let Some(Ty::Foreign(sig)) =
            self.ty_at_opt(c.callee.node_id()).map(|t| t.inner().clone())
        {
            for arg in &c.arguments {
                if let Some(e) = arg.as_expression() {
                    self.rp_expr(e);
                }
            }
            return sig.ret.repr();
        }
        // `this.#m(...)`, which the checker resolves to a method under a name
        // carrying its `#`. Without this the call answered `F64` for a body
        // the fixpoint had settled on an `i64` and the caller read the bits as
        // a double, which is what a static method used to do.
        if let Expression::PrivateFieldExpression(pf) = &c.callee {
            let obj = self.rp_expr(&pf.object);
            let _ = obj;
            let name = format!("#{}", pf.field.name);
            let recv = self.ty_at_opt(pf.object.node_id());
            if let Some(Ty::Class(cls)) = recv.map(|t| t.inner().clone()) {
                // One with type parameters of its own, under the instance's
                // name, which is what `call_target` holds.
                let name = self
                    .a
                    .call_target
                    .get(&(self.scope, c.node_id()))
                    .filter(|k| self.a.classes.get(&cls).is_some_and(|ci| ci.methods.contains_key(*k)))
                    .cloned()
                    .unwrap_or(name);
                let sig = self.a.classes.get(&cls).and_then(|ci| ci.methods.get(&name)).cloned();
                if let Some(sig) = sig {
                    for (i, arg) in c.arguments.iter().enumerate() {
                        let Some(e) = arg.as_expression() else { continue };
                        let r = self.rp_parameter_argument(e, i, &sig.params, sig.rest);
                        if r == Repr::F64
                            && i < sig.param_repr.len()
                            && sig.param_repr[i] != Repr::F64
                            && let Some(s) = self
                                .a
                                .classes
                                .get_mut(&cls)
                                .and_then(|ci| ci.methods.get_mut(&name))
                            {
                                s.param_repr[i] = Repr::F64;
                                self.changed = true;
                            }
                    }
                    return sig.ret_repr;
                }
            }
            return self.rp_args(c);
        }
        if matches!(&c.callee, Expression::Super(_)) {
            let base_info = match &self.cur_fn {
                Some(FnKey::Ctor(cls)) => self
                    .a
                    .classes
                    .get(cls)
                    .and_then(|ci| ci.base.clone())
                    .and_then(|b| {
                        let bi = self.a.classes.get(&b)?;
                        let fixed = bi.ctor_repr.len().saturating_sub(usize::from(bi.ctor_rest));
                        Some((b, bi.ctor.clone().unwrap_or_default(), bi.ctor_repr.clone(), bi.ctor_rest, fixed))
                    }),
                _ => None,
            };
            self.rp_spreads(&c.arguments);
            for (i, arg) in c.arguments.iter().enumerate() {
                let Some(e) = arg.as_expression() else { continue };
                if let Some((base, params, ctor_repr, ctor_rest, fixed)) = &base_info {
                    let r = self.rp_parameter_argument(e, i, params, *ctor_rest);
                    if r == Repr::F64 && i < *fixed && ctor_repr[i] != Repr::F64
                        && let Some(c) = self.a.classes.get_mut(base)
                    {
                        c.ctor_repr[i] = Repr::F64;
                        self.changed = true;
                    }
                } else {
                    self.rp_expr(e);
                }
            }
            return Repr::F64;
        }
        if let Expression::StaticMemberExpression(m) = &c.callee {
            let prop = m.property.name.as_str().to_string();
            // A C function through a field, whose result is held the way its
            // signature says rather than as a double. An `int32` accumulated
            // into a double cannot stay in a register across the call, so the
            // loop spilled and reloaded it every iteration; see `CType::repr`.
            if let Some(Ty::Shape(i)) = self.ty_at_opt(m.object.node_id()).map(|t| t.inner().clone())
            {
                let sig = self
                    .a
                    .shapes
                    .get(i as usize)
                    .and_then(|sh| sh.field(&prop))
                    .and_then(|(_, f)| match f.ty.inner() {
                        Ty::Foreign(sig) => Some(Arc::clone(sig)),
                        _ => None,
                    });
                if let Some(sig) = sig {
                    for arg in &c.arguments {
                        if let Some(e) = arg.as_expression() {
                            self.rp_expr(e);
                        }
                    }
                    return sig.ret.repr();
                }
            }
            // `c.m.call(recv, ...)` and `c.m.apply(recv, [...])` reach the
            // method itself, so what they answer is held the way the method
            // holds it. Without this the call answered the default and the
            // caller read an `i64` return as a double.
            if (prop == "call" || prop == "apply")
                && let Expression::StaticMemberExpression(inner) = &m.object
            {
                let of = self.ty_at_opt(inner.object.node_id()).map(|t| t.inner().clone());
                if let Some(Ty::Class(cls)) = of {
                    let mname = inner.property.name.as_str();
                    let sig = self
                        .a
                        .classes
                        .get(&cls)
                        .and_then(|ci| ci.methods.get(mname))
                        .cloned();
                    if let Some(sig) = sig {
                        self.rp_args(c);
                        return sig.ret_repr;
                    }
                }
            }
            if matches!(&m.object, Expression::Super(_)) {
                for arg in &c.arguments {
                    if let Some(e) = arg.as_expression() {
                        self.rp_expr(e);
                    }
                }
                return Repr::F64;
            }
            if let Some(g) = self.global_name(&m.object) {
                match g.as_str() {
                    // A map, a set and a record are written out of the dense
                    // snapshot the runtime builds, at whatever depth in the
                    // value they sit, and the runtime fills one with doubles.
                    // `console` prints out of the same snapshots.
                    "JSON" if prop == "stringify" => {
                        for arg in &c.arguments {
                            if let Some(e) = arg.as_expression() {
                                self.rp_expr(e);
                                if let Some(t) = self.ty_at_opt(e.node_id()) {
                                    self.demote_for_written(&t);
                                }
                            }
                        }
                        return Repr::F64;
                    }
                    "console" => {
                        for arg in &c.arguments {
                            if let Some(e) = arg.as_expression() {
                                self.rp_expr(e);
                                // Printing a map, a set or a record walks the
                                // same dense snapshot iterating one does, at
                                // whatever depth in the value it sits, and the
                                // runtime hands those back as doubles whatever
                                // the fixpoint decided about the element.
                                if let Some(t) = self.ty_at_opt(e.node_id()) {
                                    self.demote_for_written(&t);
                                }
                            }
                        }
                        return Repr::F64;
                    }
                    "Date" => {
                        for arg in &c.arguments {
                            if let Some(e) = arg.as_expression() {
                                self.rp_expr(e);
                            }
                        }
                        // `now` is the clock, which the runtime answers as an
                        // i64. Every other static comes back from a helper
                        // whose return type in `src/rt.rs` is a double, and an
                        // epoch millisecond outside the integer range is
                        // exactly what `Date.UTC` can produce.
                        return if prop == "now" { Repr::Int } else { Repr::F64 };
                    }
                    "Math" => {
                        // No arguments at all is not "every argument is an
                        // integer": `Math.min()` is +Infinity, which is the one
                        // answer an i64 cannot hold.
                        let mut all_int = !c.arguments.is_empty();
                        for arg in &c.arguments {
                            match arg.as_expression() {
                                Some(e) => all_int &= self.rp_expr(e) == Repr::Int,
                                // A spread of an array that turns out to be
                                // empty is the same case as no arguments at
                                // all, and its length is not known here.
                                None => all_int = false,
                            }
                        }
                        // A 32-bit multiply is an integer whatever it was
                        // given, because the truncation is part of the answer.
                        if prop == "imul" {
                            return Repr::Int;
                        }
                        return match prop.as_str() {
                            p if all_int
                                && (MATH_INTEGRAL.contains(&p)
                                    || matches!(p, "min" | "max")) =>
                            {
                                Repr::Int
                            }
                            _ => Repr::F64,
                        };
                    }
                    _ => {}
                }
            }
            if let Some(dep) = self.module_of(&m.object) {
                // A generic one has no key in the export list: which body a
                // set of type arguments picked is what inference worked out,
                // and it is read here for the reason the identifier form one
                // page down reads it. Falling through to `rp_args` answered
                // `F64` for a body settled on an `i64`, and `Ns.count(xs)`
                // printed 1.5e-323, which is the bits of 3.
                if let Some(key) = self.a.call_target.get(&(self.scope, c.node_id())).cloned()
                    && self.a.fns.contains_key(&key)
                {
                    return self.rp_named_call(&key, c);
                }
                let key = match dep {
                    Dep::File(f) => self.a.exports[f as usize].get(&prop).and_then(|e| e.func.clone()),
                    Dep::Wasm(w) => Some(crate::wasm::fn_key(w, &prop)),
                    Dep::Napi(_, dts) => self.a.exports[dts as usize]
                        .get(&prop)
                        .and_then(|e| e.func.clone()),
                    Dep::Builtin(_) | Dep::AnyBuiltin => None,
                };
                let Some(key) = key.filter(|k| self.a.fns.contains_key(k)) else {
                    return self.rp_args(c);
                };
                return self.rp_named_call(&key, c);
            }
            let obj_ty = self.repr_receiver(m.object.node_id());
            self.rp_expr(&m.object);
            // A member the program added, which is a top-level function under
            // a key `ext_instances` holds, so it goes through the same
            // fixpoint an ordinary call does. Without it the call answered
            // `F64` for a body settled on an `i64` and the caller read the
            // bits as a double, which is the same failure the static-method
            // comment below records. It runs before the builtin arms because
            // those answer for their own surface and an extension is not on
            // it; it cannot shadow one, a member the table already has being
            // refused where it was declared.
            let ext = self
                .a
                .ext_at(self.scope, c.node_id())
                .or_else(|| obj_ty.as_ref().and_then(|t| self.a.extension(t, prop.as_str())))
                .or_else(|| {
                    let Expression::Identifier(o) = &m.object else { return None };
                    self.a.static_extension(o.name.as_str(), prop.as_str())
                })
                .map(|s| s.ll_name.trim_start_matches("@ts.").to_string());
            if let Some(key) = ext.filter(|k| self.a.fns.contains_key(k)) {
                return self.rp_named_call(&key, c);
            }
            if let Some(Ty::Array(el)) = &obj_ty {
                let el = Arc::clone(el);
                // The loop that runs a callback is one the compiler wrote, and
                // it feeds the element and a counter. Marking happens before
                // the arguments are walked, because walking the lambda is what
                // binds its parameters.
                let er = self.elem_r(&el);
                let first = c.arguments.first().and_then(|a| a.as_expression());
                let mut acc = Repr::F64;
                match prop.as_str() {
                    "map" | "filter" | "forEach" | "some" | "every" | "find"
                    | "findIndex" => self.feed_callback(first, &[er, Repr::Int]),
                    "reduce" | "reduceRight" => {
                        // The accumulator arrives as the seed on the first
                        // turn and as the callback's own result on every one
                        // after, so it is the join of the two. Both start at
                        // `Int` and only demote, so the knot ties.
                        let seed = match c.arguments.get(1).and_then(|a| a.as_expression()) {
                            Some(e) => self.rp_expr(e),
                            None => Repr::F64,
                        };
                        acc = seed.join(self.callback_nat_ret(first));
                        self.feed_callback(first, &[acc, er]);
                    }
                    _ => {}
                }
                let mut args_repr = Vec::new();
                for arg in &c.arguments {
                    if let Some(e) = arg.as_expression() {
                        args_repr.push(self.rp_expr(e));
                    }
                }
                if el.is_num() {
                    // Every one of these puts its argument into the payload,
                    // or compares it against one.
                    let stores = matches!(
                        prop.as_str(),
                        "push" | "unshift" | "fill" | "includes" | "indexOf" | "lastIndexOf"
                    );
                    if stores && args_repr.contains(&Repr::F64) {
                        self.demote_elem();
                    }
                }
                // `map` fills a fresh payload with whatever the callback
                // returns. The closure ABI hands that back as a double, so the
                // element representation survives only where the body is
                // integral anyway.
                if matches!(prop.as_str(), "map" | "flatMap") {
                    let out = self.ty_at_opt(c.node_id());
                    if out.is_some_and(|t| self.num_array(&t)) {
                        let arg = c.arguments.first().and_then(|a| a.as_expression());
                        if self.callback_nat_ret(arg) == Repr::F64 {
                            self.demote_elem();
                        }
                    }
                }
                let el = &el;
                return match prop.as_str() {
                    "push" => Repr::Int,
                    // The methods that hand an element back are the only place
                    // the element representation escapes the payload.
                    "pop" | "shift" | "at" | "find" => self.elem_r(el),
                    "reduce" | "reduceRight" => acc,
                    _ => Repr::F64,
                };
            }
            // `forEach` over a table walks it in place and hands the callback
            // the doubles the table holds; the three views over one are
            // snapshots wherever a loop does not walk them directly, which
            // the `ForOfStatement` arm decides before it reaches here.
            if matches!(
                obj_ty.as_ref().map(|t| t.inner()),
                Some(Ty::Map(..)) | Some(Ty::Set(_)) | Some(Ty::Iter(_))
            ) && matches!(prop.as_str(), "entries" | "keys" | "values")
                && let Some(t) = obj_ty.clone() {
                    self.demote_for_snapshot(&t);
                }
            // What the helper behind this member actually answers, from the one
            // table that declares it. A member answering an `i64` keeps its
            // value an integer instead of going through a double and back, and
            // what that is worth is the loop around it: the line walk in
            // `s.indexOf("\n", p)` was doing its compare, its increment and a
            // conversion each way in floating point, which over four hundred
            // thousand lines cost as much as the searching did.
            if let Some(t) = obj_ty.as_ref()
                && let Some(m) = crate::api::method(t, prop.as_str())
                && let Some((_, r)) = crate::api::member_reprs(m, 0)
                && r == Repr::Int
            {
                self.rp_args(c);
                return Repr::Int;
            }
            // A static method is a top-level function under a key the class
            // holds, so it goes through the same fixpoint an ordinary call
            // does. Without this the call answered `F64` for a body the
            // fixpoint had settled on an `i64`, and the caller then read the
            // bits as a double: `class A { static m(): number { return 1 } }`
            // printed 5e-324, which is the bits of 1. Every static method
            // answering a number was wrong, and only a number, because that is
            // the one type with two representations.
            if let Some(cls) = self.class_value(&m.object) {
                // A generic static has no signature under its own key: this
                // call picked one instantiation and `call_target` says which.
                if let Some(key) = self.a.call_target.get(&(self.scope, c.node_id())).cloned()
                    && self.a.fns.contains_key(&key)
                {
                    return self.rp_named_call(&key, c);
                }
                if let Some(key) =
                    self.a.static_key(&cls, &prop).filter(|k| self.a.fns.contains_key(k))
                {
                    return self.rp_named_call(&key, c);
                }
            }
            // The same through a class value, where the method called is
            // whichever class the value is has: every one of them hears what
            // the call passes, and the call answers an integer only where
            // each does.
            if let Some((cls, false)) = self.statics_of(&m.object) {
                if let Some(key) = self.a.call_target.get(&(self.scope, c.node_id())).cloned()
                    && self.a.fns.contains_key(&key)
                    && self.a.static_key(&cls, &prop).is_some_and(|k| !self.a.fns.contains_key(&k))
                {
                    return self.rp_named_call(&key, c);
                }
                let keys: Vec<String> = self
                    .a
                    .static_arms(&cls, &prop, false, false)
                    .into_iter()
                    .filter_map(|arm| match arm.target {
                        crate::infer::StaticTarget::Method(key) if self.a.fns.contains_key(&key) => Some(key),
                        _ => None,
                    })
                    .collect();
                if !keys.is_empty() {
                    let mut answer = Repr::Int;
                    for key in &keys {
                        if self.rp_named_call(key, c) == Repr::F64 {
                            answer = Repr::F64;
                        }
                    }
                    return answer;
                }
            }
            let Some(Ty::Class(cname)) = obj_ty else { return self.rp_args(c) };
            // A method with type parameters of its own is a member per set of
            // arguments, under the name `call_target` holds, and one made for
            // a base is that base's. Read by the name written, it had no
            // entry, the call answered `F64` and the caller read the bits of
            // an `i64` return: `e.count()` printed 1e-323 for 2.
            let (owner, prop) = match self.a.call_target.get(&(self.scope, c.node_id())).cloned() {
                Some(target) => {
                    let mut at = Some(cname.clone());
                    let mut found = None;
                    while let Some(k) = at {
                        let ci = self.a.classes.get(&k);
                        if ci.is_some_and(|ci| ci.methods.contains_key(&target)) {
                            found = Some(k);
                            break;
                        }
                        at = ci.and_then(|ci| ci.base.clone());
                    }
                    match found {
                        Some(owner) => (owner, target),
                        None => (cname, prop),
                    }
                }
                None => (cname, prop),
            };
            let sig = self.a.classes.get(&owner).and_then(|ci| ci.methods.get(&prop)).cloned();
            let Some(sig) = sig else { return self.rp_args(c) };
            for (i, arg) in c.arguments.iter().enumerate() {
                let Some(e) = arg.as_expression() else { continue };
                let r = self.rp_parameter_argument(e, i, &sig.params, sig.rest);
                if r == Repr::F64 && i < sig.param_repr.len() && sig.param_repr[i] != Repr::F64
                    && let Some(s) =
                        self.a.classes.get_mut(&owner).and_then(|ci| ci.methods.get_mut(&prop))
                    {
                        s.param_repr[i] = Repr::F64;
                        self.changed = true;
                    }
            }
            return sig.ret_repr;
        }

        // `o[k](...)` where `k` is a name the checker settled, which is the
        // same member `[k]() { ... }` declares. Without this the call answered
        // `F64` for a body the fixpoint had settled on an `i64`, and the
        // caller read the bits as a double: `a[hash]()` printed 1.63e-322,
        // which is the bits of 33.
        if let Expression::ComputedMemberExpression(m) = &c.callee
            && let Some(name) = crate::infer::well_known_symbol_of(&m.expression)
                .map(str::to_string)
                .or_else(|| self.a.key_name(self.scope, m.expression.node_id()).map(str::to_string))
        {
            if let Some(cls) = self.class_value(&m.object)
                && let Some(key) =
                    self.a.static_key(&cls, &name).filter(|k| self.a.fns.contains_key(k))
            {
                return self.rp_named_call(&key, c);
            }
            let recv = self.ty_at_opt(m.object.node_id());
            if let Some(Ty::Class(cls)) = recv.map(|t| t.inner().clone()) {
                let sig =
                    self.a.classes.get(&cls).and_then(|ci| ci.methods.get(&name)).cloned();
                if let Some(sig) = sig {
                    self.rp_expr(&m.object);
                    for (i, arg) in c.arguments.iter().enumerate() {
                        let Some(e) = arg.as_expression() else { continue };
                        let r = self.rp_parameter_argument(e, i, &sig.params, sig.rest);
                        if r == Repr::F64
                            && i < sig.param_repr.len()
                            && sig.param_repr[i] != Repr::F64
                            && let Some(s) = self
                                .a
                                .classes
                                .get_mut(&cls)
                                .and_then(|ci| ci.methods.get_mut(&name))
                        {
                            s.param_repr[i] = Repr::F64;
                            self.changed = true;
                        }
                    }
                    return sig.ret_repr;
                }
            }
        }
        // A generic call names no function: which body a set of type arguments
        // picked is what inference worked out, and it is read here for the
        // same reason the builder reads it. Falling through to `rp_args`
        // answered `F64` for a call whose body returns an `i64`, and the
        // caller then read the bits as a double.
        // Under the scope the call is typed in: an instance's bodies past the
        // first are typed in scopes of their own, and a call there to a
        // generic function reaches the instance `call_target` filed there.
        if let Some(key) = self.a.call_target.get(&(self.scope, c.node_id()))
            .or_else(|| self.a.call_target.get(&(0, c.node_id())))
            .cloned()
            && self.a.fns.contains_key(&key)
        {
            return self.rp_named_call(&key, c);
        }
        let Expression::Identifier(id) = &c.callee else { return self.rp_args(c) };
        if let Some(sym) = self.sym_of(id)
            && self.fed.contains_key(&sym)
        {
            return self.rp_fed_call(sym, c);
        }
        let Some(name) = self.fn_key(id.name.as_str()).cloned() else { return self.rp_args(c) };
        self.rp_named_call(&name, c)
    }

    /// A call to a top-level function by its global key. An argument that has
    /// become a double demotes the parameter, which is what carries the
    /// fixpoint across a call.
    fn rp_named_call(&mut self, name: &str, c: &'a CallExpression<'a>) -> Repr {
        self.feed_named_call(name, c);
        let sig = self.a.fns[name].clone();
        let fixed = if sig.rest { sig.params.len() - 1 } else { sig.params.len() };
        for (i, arg) in c.arguments.iter().enumerate() {
            let Some(e) = arg.as_expression() else { continue };
            let r = self.rp_parameter_argument(e, i, &sig.params, sig.rest);
            // A wasm export's parameters are the module's own types and the
            // wrapper is already written for them, so a double argument is
            // converted at the call site rather than moving the signature.
            if r == Repr::F64 && i < fixed && sig.param_repr[i] != Repr::F64
                && !self.a.wasm_fns.contains(name)
                && !self.a.native_fns.contains_key(&sig.ll_name)
                && let Some(f) = self.a.fns.get_mut(name)
            {
                f.param_repr[i] = Repr::F64;
                self.changed = true;
            }
        }
        sig.ret_repr
    }

    fn target_repr(&mut self, t: &'a AssignmentTarget<'a>) -> Repr {
        match t {
            AssignmentTarget::AssignmentTargetIdentifier(id) => match self.sym_of(id) {
                Some(s) => self.var_r(s),
                None => Repr::F64,
            },
            AssignmentTarget::PrivateFieldExpression(p) => {
                let obj_ty = self.repr_receiver(p.object.node_id());
                let name = format!("#{}", p.field.name);
                match obj_ty {
                    Some(Ty::Class(c)) => self
                        .a
                        .classes
                        .get(&c)
                        .and_then(|ci| ci.field(&name))
                        .map(|(_, f)| f.repr)
                        .unwrap_or(Repr::F64),
                    _ => Repr::F64,
                }
            }
            AssignmentTarget::StaticMemberExpression(m) => {
                if let Some((c, exact)) = self.statics_of(&m.object) {
                    return self.static_repr(&c, m.property.name.as_str(), exact);
                }
                let obj_ty = self.repr_receiver(m.object.node_id());
                match obj_ty {
                    Some(Ty::Class(c)) => self
                        .a
                        .classes
                        .get(&c)
                        .and_then(|ci| ci.field(m.property.name.as_str()))
                        .map(|(_, f)| f.repr)
                        .unwrap_or(Repr::F64),
                    Some(Ty::Shape(i)) => {
                        self.shape_field_repr(i, m.property.name.as_str())
                    }
                    _ => Repr::F64,
                }
            }
            _ => Repr::F64,
        }
    }

    fn simple_target_repr(&mut self, t: &'a SimpleAssignmentTarget<'a>) -> Repr {
        match t {
            SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => match self.sym_of(id) {
                Some(s) => self.var_r(s),
                None => Repr::F64,
            },
            SimpleAssignmentTarget::StaticMemberExpression(m) => {
                let obj_ty = self.repr_receiver(m.object.node_id());
                match obj_ty {
                    Some(Ty::Class(c)) => self
                        .a
                        .classes
                        .get(&c)
                        .and_then(|ci| ci.field(m.property.name.as_str()))
                        .map(|(_, f)| f.repr)
                        .unwrap_or(Repr::F64),
                    Some(Ty::Shape(i)) => {
                        self.shape_field_repr(i, m.property.name.as_str())
                    }
                    _ => Repr::F64,
                }
            }
            _ => Repr::F64,
        }
    }

    /// `[a, b] = [b, a]`: each target takes what the position it names was
    /// written as, so a swap of two integers leaves them integers. Anything
    /// read out of a value rather than written here comes back a double, a
    /// tuple's slots and a layout's fields being stored as one wherever this
    /// cannot see them, and a target it lands in is one.
    fn rp_pattern_assign(&mut self, a: &'a AssignmentExpression<'a>) {
        if let (AssignmentTarget::ArrayAssignmentTarget(p), Expression::ArrayExpression(list)) = (&a.left, a.right.without_parentheses())
            && p.rest.is_none()
            && list.elements.iter().all(|e| e.as_expression().is_some())
        {
            let written: Vec<Repr> = list.elements.iter().filter_map(|e| e.as_expression()).map(|e| self.rp_expr(e)).collect();
            for (i, el) in p.elements.iter().enumerate() {
                let Some(el) = el else { continue };
                let r = written.get(i).copied().unwrap_or(Repr::F64);
                self.rp_assign_default(el, r);
            }
            return;
        }
        self.rp_expr(&a.right);
        self.rp_assign_into(&a.left, Repr::F64);
    }

    fn rp_assign_default(&mut self, el: &'a AssignmentTargetMaybeDefault<'a>, r: Repr) {
        match el {
            AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(d) => {
                let init = self.rp_expr(&d.init);
                self.rp_assign_into(&d.binding, r.join(init));
            }
            other => {
                if let Some(target) = other.as_assignment_target() {
                    self.rp_assign_into(target, r);
                }
            }
        }
    }

    fn rp_assign_into(&mut self, t: &'a AssignmentTarget<'a>, r: Repr) {
        match t {
            AssignmentTarget::ArrayAssignmentTarget(p) => {
                for el in p.elements.iter().flatten() {
                    self.rp_assign_default(el, Repr::F64);
                }
                if let Some(rest) = &p.rest {
                    self.rp_assign_into(&rest.target, Repr::F64);
                }
            }
            AssignmentTarget::ObjectAssignmentTarget(p) => {
                for prop in &p.properties {
                    match prop {
                        AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(pi) => {
                            if let Some(init) = &pi.init {
                                self.rp_expr(init);
                            }
                            if let Some(s) = self.sym_of(&pi.binding)
                                && self.var_ty_of(s).is_some_and(|t| t.is_num())
                            {
                                self.demote_var(s);
                            }
                        }
                        AssignmentTargetProperty::AssignmentTargetPropertyProperty(pp) => self.rp_assign_default(&pp.binding, Repr::F64),
                    }
                }
                if let Some(rest) = &p.rest {
                    self.rp_assign_into(&rest.target, Repr::F64);
                }
            }
            simple => {
                if let AssignmentTarget::ComputedMemberExpression(m) = simple {
                    self.rp_expr(&m.object);
                    self.rp_expr(&m.expression);
                }
                self.demote_target(simple, r);
            }
        }
    }

    fn demote_target(&mut self, t: &'a AssignmentTarget<'a>, r: Repr) {
        if r != Repr::F64 {
            return;
        }
        match t {
            AssignmentTarget::AssignmentTargetIdentifier(id) => {
                if let Some(s) = self.sym_of(id)
                    && self.var_ty_of(s).is_some_and(|t| t.is_num())
                {
                    self.demote_var(s);
                }
            }
            AssignmentTarget::PrivateFieldExpression(p) => {
                let obj_ty = self.repr_receiver(p.object.node_id());
                if let Some(Ty::Class(c)) = obj_ty {
                    let name = format!("#{}", p.field.name);
                    self.demote_field(&c, &name, Repr::F64);
                }
            }
            AssignmentTarget::StaticMemberExpression(m) => {
                if let Some((c, exact)) = self.statics_of(&m.object) {
                    self.demote_static(&c, m.property.name.as_str(), exact);
                    return;
                }
                let obj_ty = self.repr_receiver(m.object.node_id());
                match obj_ty {
                    Some(Ty::Class(c)) => {
                        let f = m.property.name.as_str().to_string();
                        self.demote_field(&c, &f, Repr::F64);
                    }
                    Some(Ty::Shape(i)) => {
                        let f = m.property.name.as_str().to_string();
                        self.demote_shape_field(i, &f, Repr::F64);
                    }
                    _ => {}
                }
            }
            AssignmentTarget::ComputedMemberExpression(m) => {
                let obj_ty = self.repr_receiver(m.object.node_id());
                if let Some(Ty::Array(el)) = obj_ty.as_ref().map(|t| t.inner())
                    && el.is_num()
                {
                    self.demote_elem();
                }
            }
            _ => {}
        }
    }
}

/// Whether an expression is arithmetic that may answer `-0` from operands
/// that are not, which is the side of a sum to read second.
fn signs_zero(e: &Expression<'_>) -> bool {
    match e.without_parentheses() {
        Expression::BinaryExpression(b) => matches!(
            b.operator,
            BinaryOperator::Addition | BinaryOperator::Subtraction | BinaryOperator::Multiplication | BinaryOperator::Remainder
        ),
        Expression::UnaryExpression(u) => u.operator == UnaryOperator::UnaryNegation,
        _ => false,
    }
}

/// Both operands name one binding, so a product of them is a square.
fn same_binding(a: &Expression<'_>, b: &Expression<'_>) -> bool {
    match (a.without_parentheses(), b.without_parentheses()) {
        (Expression::Identifier(x), Expression::Identifier(y)) => {
            x.name == y.name
        }
        _ => false,
    }
}

/// What `yield* subject` hands over, one at a time.
fn delegated_elem(t: &Ty) -> Option<Ty> {
    match t.inner() {
        Ty::Gen(e, ..) | Ty::AsyncGen(e) | Ty::Array(e) | Ty::Iter(e) | Ty::Set(e) => {
            Some((**e).clone())
        }
        Ty::Str => Some(Ty::Str),
        _ => None,
    }
}
