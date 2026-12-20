//! Pass 0: prove which array accesses are in range.
//!
//! Purely syntactic, and it runs before pass A because whether `a[i]` has type
//! `T` or `T | undefined` depends on the answer.

use super::*;
use oxc_ast::AstKind;

impl<'a> Infer<'a> {
    /// A call that cannot change an array's length, whoever it is called on.
    ///
    /// Everything in `Math` and `Number` answers from its arguments, and every
    /// string method leaves its receiver alone and hands back a new value. A
    /// call to anything else may reach any array the program holds, including
    /// through a closure, so it has to count as opaque.
    fn harmless_call(&self, c: &'a CallExpression<'a>) -> bool {
        let Expression::StaticMemberExpression(m) = &c.callee else { return false };
        let prop = m.property.name.as_str();
        if let Some(g) = self.global_name(&m.object) {
            return matches!(g.as_str(), "Math" | "Number");
        }
        matches!(self.a.ty.get(&m.object.node_id()).map(|t| t.inner()), Some(Ty::Str))
            && crate::api::find("String.prototype", prop).is_some()
    }

    pub(super) fn bce_pass(&mut self, program: &'a Program<'a>) {
        // The top level is one body and a fact travels across it: the `const`
        // in the third statement bounds the loop in the tenth. So the lengths
        // are gathered over the whole list before any of it is walked.
        let tops: Vec<crate::loader::Top<'a>> = crate::loader::top_level(&program.body).into_iter().collect();
        let outer: Vec<&'a Statement<'a>> = tops
            .iter()
            .filter_map(|t| match t {
                crate::loader::Top::Stmt(s) => Some(*s),
                _ => None,
            })
            .collect();
        self.len_facts = self.len_facts_of(outer.iter().copied());
        for top in tops {
            match top {
                crate::loader::Top::Fn(f) => {
                    if let Some(b) = &f.body {
                        self.bce_body(&b.statements);
                    }
                }
                crate::loader::Top::Class(c, _) => {
                    for el in &c.body.body {
                        if let ClassElement::MethodDefinition(m) = el
                            && let Some(b) = &m.value.body
                        {
                            self.bce_body(&b.statements);
                        }
                    }
                }
                crate::loader::Top::Arrow(a, ..) => {
                    if let ArrowFunctionBody::FunctionBody(b) = &a.body {
                        self.bce_body(&b.statements);
                    }
                }
                crate::loader::Top::Stmt(other) => self.bce_stmt(other),
            }
        }
        self.len_facts.clear();
    }

    /// One function body, with the lengths its own statements say.
    ///
    /// The top level's are put aside rather than shared: a name a function
    /// reads is a module binding, and this pass does not follow one to the
    /// statement that wrote it.
    fn bce_body(&mut self, stmts: &'a oxc_allocator::Vec<'a, Statement<'a>>) {
        let here = self.len_facts_of(stmts.iter());
        let saved = std::mem::replace(&mut self.len_facts, here);
        for s in stmts {
            self.bce_stmt(s);
        }
        self.len_facts = saved;
    }

    /// Which typed arrays in this body have their length under a name already.
    ///
    /// `const data = new Float64Array(N)` says `data.length === N`, and says it
    /// for as long as `data` exists rather than only at that statement: a
    /// view's length is its buffer's, the buffer here is the view's own and no
    /// other name in the program reaches it, and the only two things that
    /// change a buffer's length are `resize` and `transfer`. Both have to be
    /// spelled through `.buffer`, so a body that never writes the word cannot
    /// have taken the fact away.
    ///
    /// That last test is the crude one and is deliberately so. It is a
    /// substring of the file rather than a walk looking for the member, which
    /// costs a program that has a variable called `buffer` an optimisation and
    /// cannot cost one a wrong answer. Sharpening it means a walk that finds
    /// every route to a view's buffer including a destructuring, which is more
    /// machinery than the fact is worth until something needs it.
    fn len_facts_of(
        &self,
        stmts: impl Iterator<Item = &'a Statement<'a>>,
    ) -> std::collections::BTreeMap<SymbolId, SymbolId> {
        let mut found: std::collections::BTreeMap<SymbolId, SymbolId> = Default::default();
        if self.graph.unit(self.file).source.contains("buffer") {
            return found;
        }
        let mut consts: std::collections::BTreeSet<SymbolId> = Default::default();
        let mut views: Vec<(SymbolId, SymbolId)> = Vec::new();
        for s in stmts {
            let Statement::VariableDeclaration(d) = s else { continue };
            if d.kind != VariableDeclarationKind::Const {
                continue;
            }
            for x in &d.declarations {
                let BindingPattern::BindingIdentifier(id) = &x.id else { continue };
                let Some(bound_here) = self.binding_sym(id) else { continue };
                consts.insert(bound_here);
                let Some(Expression::NewExpression(n)) = x.init.as_ref() else { continue };
                // A typed array and nothing else. `new Array(n)` has the
                // length too and `push` then changes it, where a view's cannot
                // change without its buffer's doing so first.
                let Expression::Identifier(ctor) = &n.callee else { continue };
                // `Buffer` is `Prim::U8B` and is not a constructor a program writes.
                let width = crate::ty::Prim::from_name(ctor.name.as_str());
                if !matches!(width, Some(w) if w != crate::ty::Prim::U8B) {
                    continue;
                }
                // Built from a length. `new Float64Array(sab)` is a window on
                // bytes somebody else owns and says nothing about how many.
                let Some(Expression::Identifier(len)) =
                    n.arguments.first().and_then(|a| a.as_expression())
                else {
                    continue;
                };
                if let Some(bound) = self.sym_of(len) {
                    views.push((bound_here, bound));
                }
            }
        }
        // The bound has to be a `const` of this body's too, or it is a name
        // something else may move under the loop.
        for (arr, bound) in views {
            if consts.contains(&bound) {
                found.insert(arr, bound);
            }
        }
        found
    }

    /// Recognises `for (let i = <const >= 0>; i < a.length; i++)` where neither
    /// `i` nor `a` is disturbed by the body. Inside such a loop `a[i]` cannot
    /// be out of range, so the check is dropped entirely and the load becomes a
    /// plain `getelementptr` that LLVM is free to vectorise.
    fn loop_fact(&self, s: &'a ForStatement<'a>) -> Option<LoopFact> {
        let Some(ForStatementInit::VariableDeclaration(d)) = &s.init else { return None };
        if d.declarations.len() != 1 {
            return None;
        }
        let decl = &d.declarations[0];
        let BindingPattern::BindingIdentifier(id) = &decl.id else { return None };
        let iv = self.binding_sym(id)?;
        let start_ok = match &decl.init {
            Some(Expression::NumericLiteral(n)) => n.value >= 0.0 && is_integral(n.value),
            _ => false,
        };
        if !start_ok {
            return None;
        }

        let Some(Expression::BinaryExpression(test)) = &s.test else { return None };
        if test.operator != BinaryOperator::LessThan {
            return None;
        }
        let Expression::Identifier(lhs) = &test.left else { return None };
        if self.sym_of(lhs) != Some(iv) {
            return None;
        }
        // Two ways the bound says how far the loop goes. `i < a.length` reads
        // it off the array, and `i < N` reads it off a name the array's own
        // length is known to equal, which is what `len_facts_of` proved.
        let (arr, bound_lens) = match &test.right {
            Expression::StaticMemberExpression(len) if len.property.name.as_str() == "length" => {
                let Expression::Identifier(arr_id) = &len.object else { return None };
                (Some(self.sym_of(arr_id)?), Vec::new())
            }
            Expression::Identifier(n) => {
                let bound = self.sym_of(n)?;
                let mut lens: Vec<SymbolId> = self
                    .len_facts
                    .iter()
                    .filter(|(_, b)| **b == bound)
                    .map(|(a, _)| *a)
                    .collect();
                lens.sort();
                if lens.is_empty() {
                    return None;
                }
                (None, lens)
            }
            _ => return None,
        };

        let Some(Expression::UpdateExpression(u)) = &s.update else { return None };
        let SimpleAssignmentTarget::AssignmentTargetIdentifier(uid) = &u.argument else {
            return None;
        };
        if self.sym_of(uid) != Some(iv) || u.operator != oxc_syntax::operator::UpdateOperator::Increment
        {
            return None;
        }

        // The body must not move the induction variable or resize the array.
        let mut eff = Effects {
            exempt: arr.map(|a| (iv, a)),
            // A store into a typed array cannot lengthen it, so `data[i] = y`
            // is not the reason to give this fact up. `resized` is about an
            // ordinary array, where a store past the end is what grows it.
            views: bound_lens.iter().copied().collect(),
            ..Effects::default()
        };
        self.collect_effects(&s.body, &mut eff);
        if eff.assigned.contains(&iv) || eff.opaque_call {
            return None;
        }
        for a in arr.iter().chain(&bound_lens) {
            if eff.assigned.contains(a) || eff.resized.contains(a) {
                return None;
            }
        }
        // A store at the induction variable into some *other* array cannot
        // grow that array once it is as long as this loop's bound. The array
        // has to be one nothing else in the body resizes, or the guard would
        // stop holding partway through.
        //
        // Only for the `a.length` shape: the guard the builder emits tests
        // every guarded array against `bound.length`, and there is no such
        // array to test against where the bound is a plain name.
        let mut guarded: Vec<SymbolId> = match arr {
            None => Vec::new(),
            Some(arr) => eff
                .at_iv
                .iter()
                .copied()
                .filter(|b| {
                    *b != arr && !eff.resized_elsewhere.contains(b) && !eff.assigned.contains(b)
                })
                .collect(),
        };
        guarded.sort();
        Some(LoopFact {
            guarded,
            iv,
            bound_array: arr,
            bound_lens,
            nonneg: true,
            slice: None,
            first_step: None,
            moved: Vec::new(),
            at: None,
        })
    }

    /// Recognises `for (let i = from; i < to; i++)`, and `for (...; i < to;
    /// i++)` over a counter declared before the loop, where both ends are
    /// plain names rather than anything this pass can bound.
    ///
    /// Nothing about the range is provable here and one test outside the loop
    /// settles all of it: `from >= 0 && to <= a.length` makes every `a[i]`
    /// inside in range. So the accesses are recorded rather than marked, and
    /// `for_stmt` emits the loop twice.
    ///
    /// Both ends are read again outside the loop, which is why they have to be
    /// names: an expression evaluated twice is a second effect, and the guard
    /// is not written in the program for anyone to see it happen.
    fn slice_fact(&self, s: &'a ForStatement<'a>) -> Option<LoopFact> {
        let Some(Expression::BinaryExpression(test)) = &s.test else { return None };
        if test.operator != BinaryOperator::LessThan {
            return None;
        }
        let Expression::Identifier(lhs) = &test.left else { return None };
        let iv = self.sym_of(lhs)?;
        let Expression::Identifier(rhs) = &test.right else { return None };
        let to = self.sym_of(rhs)?;
        // `let i = from` starts the counter at a name read before the loop; a
        // counter declared outside it starts wherever the initialiser, if
        // any, leaves it, which is read after that has run.
        let (from, after_init) = match &s.init {
            Some(ForStatementInit::VariableDeclaration(d)) => {
                if d.declarations.len() != 1 {
                    return None;
                }
                let decl = &d.declarations[0];
                let BindingPattern::BindingIdentifier(id) = &decl.id else { return None };
                if self.binding_sym(id)? != iv {
                    return None;
                }
                let Some(Expression::Identifier(start)) = &decl.init else { return None };
                (self.sym_of(start)?, false)
            }
            _ => (iv, true),
        };
        if (!after_init && from == iv) || to == iv {
            return None;
        }

        let Some(Expression::UpdateExpression(u)) = &s.update else { return None };
        let SimpleAssignmentTarget::AssignmentTargetIdentifier(uid) = &u.argument else {
            return None;
        };
        if self.sym_of(uid) != Some(iv)
            || u.operator != oxc_syntax::operator::UpdateOperator::Increment
        {
            return None;
        }
        let first_step = self.forward_steps(iv, &s.body)?;

        // Nothing the guard rests on may move under it: neither end of the
        // range, the induction variable other than forward, nor any array's
        // length. A call this pass cannot see into could do any of them.
        let mut eff = Effects { views: self.len_facts.keys().copied().collect(), ..Effects::default() };
        self.collect_effects(&s.body, &mut eff);
        if eff.opaque_call
            || (first_step.is_none() && eff.assigned.contains(&iv))
            || (!after_init && eff.assigned.contains(&from))
            || eff.assigned.contains(&to)
        {
            return None;
        }
        for a in self.len_facts.keys() {
            if eff.assigned.contains(a) || eff.resized.contains(a) {
                return None;
            }
        }
        let mut moved: Vec<SymbolId> = eff.assigned.iter().chain(&eff.resized).copied().collect();
        moved.sort();
        moved.dedup();
        Some(LoopFact {
            guarded: Vec::new(),
            iv,
            bound_array: None,
            bound_lens: Vec::new(),
            nonneg: false,
            slice: Some((from, to)),
            first_step,
            moved,
            at: Some(s.node_id()),
        })
    }

    /// Where a loop body first moves its counter, when every write to it is a
    /// step forward by a whole number: `i++`, `++i` or `i += 2`. A counter
    /// that only climbs and starts at zero or above never goes below it, so
    /// one test before the loop covers every turn; anything else, or a step
    /// inside a nested loop or function where the order in the text is not
    /// the order it runs in, answers `None`. `Some(None)` is a body that never
    /// writes it.
    fn forward_steps(&self, iv: SymbolId, body: &'a Statement<'a>) -> Option<Option<u32>> {
        use oxc_span::GetSpan;
        let sem = self.sem();
        let scoping = sem.scoping();
        let local = iv.index().checked_sub(self.graph.unit(self.file).sym_base)?;
        if local >= scoping.symbols_len() {
            return None;
        }
        let nodes = sem.nodes();
        let inside = body.span();
        let mut first: Option<u32> = None;
        for r in scoping.get_resolved_references(SymbolId::from_usize(local)) {
            if !r.is_write() {
                continue;
            }
            let at = nodes.kind(r.node_id()).span();
            if at.start < inside.start || at.end > inside.end {
                continue;
            }
            let forward = match nodes.parent_kind(r.node_id()) {
                AstKind::UpdateExpression(u) => u.operator == oxc_syntax::operator::UpdateOperator::Increment,
                AstKind::AssignmentExpression(a) => {
                    a.operator == oxc_syntax::operator::AssignmentOperator::Addition
                        && matches!(&a.right, Expression::NumericLiteral(n) if n.value >= 0.0 && n.value.fract() == 0.0)
                }
                _ => false,
            };
            if !forward {
                return None;
            }
            let mut node = nodes.parent_id(r.node_id());
            loop {
                let kind = nodes.kind(node);
                if kind.span() == inside {
                    break;
                }
                if matches!(
                    kind,
                    AstKind::ForStatement(_)
                        | AstKind::ForInStatement(_)
                        | AstKind::ForOfStatement(_)
                        | AstKind::WhileStatement(_)
                        | AstKind::DoWhileStatement(_)
                        | AstKind::Function(_)
                        | AstKind::ArrowFunctionExpression(_)
                ) {
                    return None;
                }
                let up = nodes.parent_id(node);
                if up == node {
                    return None;
                }
                node = up;
            }
            first = Some(first.map_or(at.start, |f| f.min(at.start)));
        }
        Some(first)
    }

    fn collect_effects(&self, s: &'a Statement<'a>, eff: &mut Effects) {
        match s {
            Statement::ExpressionStatement(e) => self.effects_expr(&e.expression, eff),
            Statement::BlockStatement(b) => {
                for x in &b.body {
                    self.collect_effects(x, eff);
                }
            }
            Statement::IfStatement(i) => {
                self.effects_expr(&i.test, eff);
                self.collect_effects(&i.consequent, eff);
                if let Some(a) = &i.alternate {
                    self.collect_effects(a, eff);
                }
            }
            Statement::WhileStatement(w) => {
                self.effects_expr(&w.test, eff);
                self.collect_effects(&w.body, eff);
            }
            Statement::ForStatement(f) => {
                if let Some(ForStatementInit::VariableDeclaration(d)) = &f.init {
                    for x in &d.declarations {
                        if let Some(i) = &x.init {
                            self.effects_expr(i, eff);
                        }
                    }
                }
                if let Some(t) = &f.test {
                    self.effects_expr(t, eff);
                }
                if let Some(u) = &f.update {
                    self.effects_expr(u, eff);
                }
                self.collect_effects(&f.body, eff);
            }
            Statement::ForOfStatement(f) => {
                self.effects_expr(&f.right, eff);
                self.collect_effects(&f.body, eff);
            }
            Statement::ForInStatement(f) => {
                self.effects_expr(&f.right, eff);
                self.collect_effects(&f.body, eff);
            }
            Statement::VariableDeclaration(d) => {
                for x in &d.declarations {
                    if let Some(i) = &x.init {
                        self.effects_expr(i, eff);
                    }
                }
            }
            Statement::ReturnStatement(r) => {
                if let Some(e) = &r.argument {
                    self.effects_expr(e, eff);
                }
            }
            _ => {}
        }
    }

    fn effects_expr(&self, e: &'a Expression<'a>, eff: &mut Effects) {
        match e {
            Expression::AssignmentExpression(a) => {
                match &a.left {
                    AssignmentTarget::AssignmentTargetIdentifier(id) => {
                        if let Some(s) = self.sym_of(id) {
                            eff.assigned.insert(s);
                        }
                    }
                    // `a.length = n` is the one write that shrinks an array
                    // without a call.
                    AssignmentTarget::StaticMemberExpression(m) if m.property.name == "length" => {
                        if let Expression::Identifier(id) = &m.object
                            && let Some(s) = self.sym_of(id)
                        {
                            eff.resized.insert(s);
                            eff.resized_elsewhere.insert(s);
                        }
                        self.effects_expr(&m.object, eff);
                    }
                    AssignmentTarget::ComputedMemberExpression(m) => {
                        // A store can extend the array, which changes `length`.
                        // The one that cannot is the store the fact under test
                        // already bounds: `a[i] = v` inside `i < a.length` is
                        // in range whenever the fact holds, so it leaves the
                        // length alone and the fact holds on the next turn too.
                        if let Expression::Identifier(id) = &m.object
                            && let Some(s) = self.sym_of(id)
                        {
                            if eff.indexed_at_iv(self, &m.expression) {
                                eff.at_iv.insert(s);
                            } else {
                                eff.resized_elsewhere.insert(s);
                            }
                            if !eff.bounded_store(self, s, &m.expression) {
                                eff.resized.insert(s);
                            }
                        }
                        self.effects_expr(&m.expression, eff);
                    }
                    _ => {}
                }
                self.effects_expr(&a.right, eff);
            }
            Expression::UpdateExpression(u) => match &u.argument {
                SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => {
                    if let Some(s) = self.sym_of(id) {
                        eff.assigned.insert(s);
                    }
                }
                SimpleAssignmentTarget::StaticMemberExpression(m) if m.property.name == "length" => {
                    if let Expression::Identifier(id) = &m.object
                        && let Some(s) = self.sym_of(id)
                    {
                        eff.resized.insert(s);
                        eff.resized_elsewhere.insert(s);
                    }
                }
                _ => {}
            },
            Expression::CallExpression(c) => {
                if !self.harmless_call(c) {
                    eff.opaque_call = true;
                }
                if let Expression::StaticMemberExpression(m) = &c.callee {
                    let p = m.property.name.as_str();
                    if (p == "push" || p == "pop")
                        && let Expression::Identifier(id) = &m.object
                        && let Some(s) = self.sym_of(id)
                    {
                        eff.resized.insert(s);
                        eff.resized_elsewhere.insert(s);
                    }
                    self.effects_expr(&m.object, eff);
                }
                for arg in &c.arguments {
                    if let Some(x) = arg.as_expression() {
                        self.effects_expr(x, eff);
                    }
                }
            }
            Expression::BinaryExpression(b) => {
                self.effects_expr(&b.left, eff);
                self.effects_expr(&b.right, eff);
            }
            Expression::LogicalExpression(b) => {
                self.effects_expr(&b.left, eff);
                self.effects_expr(&b.right, eff);
            }
            Expression::ConditionalExpression(c) => {
                self.effects_expr(&c.test, eff);
                self.effects_expr(&c.consequent, eff);
                self.effects_expr(&c.alternate, eff);
            }
            Expression::UnaryExpression(u) => self.effects_expr(&u.argument, eff),
            Expression::ParenthesizedExpression(p) => {
                self.effects_expr(&p.expression, eff)
            }
            Expression::ComputedMemberExpression(m) => {
                self.effects_expr(&m.object, eff);
                self.effects_expr(&m.expression, eff);
            }
            Expression::StaticMemberExpression(m) => {
                self.effects_expr(&m.object, eff)
            }
            Expression::TemplateLiteral(t) => {
                for x in &t.expressions {
                    self.effects_expr(x, eff);
                }
            }
            Expression::NewExpression(n) => {
                for arg in &n.arguments {
                    if let Some(x) = arg.as_expression() {
                        self.effects_expr(x, eff);
                    }
                }
            }
            _ => {}
        }
    }

    fn bce_stmt(&mut self, s: &'a Statement<'a>) {
        match s {
            Statement::ForStatement(f) => {
                // The bound the loop's own shape proves, or the range a test
                // outside it would. Never both: the first is what the second
                // is a fallback for.
                let fact = self.loop_fact(f).or_else(|| self.slice_fact(f));
                if let Some(t) = &f.test {
                    self.bce_expr(t);
                }
                let pushed = fact.is_some();
                if let Some(fact) = fact {
                    if !fact.guarded.is_empty() {
                        let bound = fact.bound_array.expect("a fact names its bound");
                        self.a.loop_guards.insert(
                            f.node_id(),
                            LoopGuard { bound, guarded: fact.guarded.clone() },
                        );
                    }
                    // Empty until the body is walked, which is what fills it.
                    if let Some((from, to)) = fact.slice {
                        self.a.slice_guards.insert(
                            f.node_id(),
                            crate::infer::SliceGuard {
                                from,
                                to,
                                after_init: from == fact.iv,
                                arrays: Vec::new(),
                                accesses: Vec::new(),
                            },
                        );
                    }
                    self.loop_facts.push(fact);
                }
                self.bce_stmt(&f.body);
                if pushed {
                    self.loop_facts.pop();
                }
                // A guard nothing turned out to need is not a loop worth
                // emitting twice.
                if self.a.slice_guards.get(&f.node_id()).is_some_and(|g| g.accesses.is_empty()) {
                    self.a.slice_guards.remove(&f.node_id());
                }
            }
            Statement::BlockStatement(b) => {
                for x in &b.body {
                    self.bce_stmt(x);
                }
            }
            Statement::IfStatement(i) => {
                self.bce_expr(&i.test);
                self.bce_stmt(&i.consequent);
                if let Some(a) = &i.alternate {
                    self.bce_stmt(a);
                }
            }
            Statement::WhileStatement(w) => {
                self.bce_expr(&w.test);
                self.bce_stmt(&w.body);
            }
            Statement::DoWhileStatement(w) => {
                self.bce_stmt(&w.body);
                self.bce_expr(&w.test);
            }
            Statement::LabeledStatement(l) => self.bce_stmt(&l.body),
            Statement::ForOfStatement(f) => self.bce_stmt(&f.body),
            Statement::ForInStatement(f) => self.bce_stmt(&f.body),
            Statement::ExpressionStatement(e) => self.bce_expr(&e.expression),
            Statement::VariableDeclaration(d) => {
                for x in &d.declarations {
                    if let Some(i) = &x.init {
                        self.bce_expr(i);
                    }
                }
            }
            Statement::ReturnStatement(r) => {
                if let Some(e) = &r.argument {
                    self.bce_expr(e);
                }
            }
            _ => {}
        }
    }

    fn in_bounds(&self, m: &'a ComputedMemberExpression<'a>) -> bool {
        let Expression::Identifier(arr) = &m.object else { return false };
        let Expression::Identifier(idx) = &m.expression else { return false };
        let (Some(a), Some(i)) = (self.sym_of(arr), self.sym_of(idx)) else { return false };
        self.loop_facts.iter().any(|f| {
            f.iv == i && f.nonneg && (f.bound_array == Some(a) || f.bound_lens.contains(&a))
        })
    }

    /// The loop whose range test would make this access safe, and the array
    /// that test has to name.
    ///
    /// A typed array whose length is under a name, which is the same fact the
    /// bound above rests on, or an array the body neither assigns nor
    /// shrinks: with no call in the body nothing else can, so the length the
    /// test reads before the loop is the length for all of it. The access has
    /// to come before the body first steps the counter, or it may be at `to`.
    fn under_slice(&self, m: &'a ComputedMemberExpression<'a>) -> Option<(NodeId, SymbolId)> {
        let Expression::Identifier(arr) = &m.object else { return None };
        let Expression::Identifier(idx) = &m.expression else { return None };
        let (Some(a), Some(i)) = (self.sym_of(arr), self.sym_of(idx)) else { return None };
        // The innermost loop that has this variable, which is the one whose
        // range the access is inside.
        let f = self.loop_facts.iter().rev().find(|f| f.iv == i && f.slice.is_some())?;
        if f.first_step.is_some_and(|step| step <= m.span.start) {
            return None;
        }
        if !self.len_facts.contains_key(&a) && f.moved.contains(&a) {
            return None;
        }
        Some((f.at?, a))
    }

    /// The access filed under the loop whose guard would make it safe.
    fn note_slice(&mut self, m: &'a ComputedMemberExpression<'a>, node: NodeId) {
        let Some((at, arr)) = self.under_slice(m) else { return };
        let Some(g) = self.a.slice_guards.get_mut(&at) else { return };
        if !g.arrays.contains(&arr) {
            g.arrays.push(arr);
        }
        g.accesses.push(node);
    }

    fn bce_expr(&mut self, e: &'a Expression<'a>) {
        match e {
            Expression::ComputedMemberExpression(m) => {
                if self.in_bounds(m) {
                    self.a.unchecked.insert(e.node_id());
                } else {
                    self.note_slice(m, e.node_id());
                }
                self.bce_expr(&m.object);
                self.bce_expr(&m.expression);
            }
            Expression::AssignmentExpression(a) => {
                if let AssignmentTarget::ComputedMemberExpression(m) = &a.left {
                    if self.in_bounds(m) {
                        self.a.unchecked.insert(a.left.node_id());
                    } else {
                        self.note_slice(m, a.left.node_id());
                    }
                    self.bce_expr(&m.expression);
                }
                self.bce_expr(&a.right);
            }
            Expression::BinaryExpression(b) => {
                self.bce_expr(&b.left);
                self.bce_expr(&b.right);
            }
            Expression::LogicalExpression(b) => {
                self.bce_expr(&b.left);
                self.bce_expr(&b.right);
            }
            Expression::ConditionalExpression(c) => {
                self.bce_expr(&c.test);
                self.bce_expr(&c.consequent);
                self.bce_expr(&c.alternate);
            }
            Expression::UnaryExpression(u) => self.bce_expr(&u.argument),
            Expression::ParenthesizedExpression(p) => self.bce_expr(&p.expression),
            // `a[i]!` and `a[i] as T` are the index read with a wrapper on it,
            // and not walking through them left the read checked. That costs
            // the loop a second exit, which is enough on its own to stop the
            // vectoriser.
            Expression::TSNonNullExpression(t) => self.bce_expr(&t.expression),
            Expression::TSAsExpression(t) => self.bce_expr(&t.expression),
            Expression::TSSatisfiesExpression(t) => self.bce_expr(&t.expression),
            Expression::SequenceExpression(sq) => {
                for x in &sq.expressions {
                    self.bce_expr(x);
                }
            }
            Expression::StaticMemberExpression(m) => self.bce_expr(&m.object),
            Expression::CallExpression(c) => {
                if let Expression::StaticMemberExpression(m) = &c.callee {
                    self.bce_expr(&m.object);
                }
                for arg in &c.arguments {
                    if let Some(x) = arg.as_expression() {
                        self.bce_expr(x);
                    }
                }
            }
            Expression::TemplateLiteral(t) => {
                for x in &t.expressions {
                    self.bce_expr(x);
                }
            }
            _ => {}
        }
    }
}
