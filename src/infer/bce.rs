//! Pass 0: prove which array accesses are in range.
//!
//! Purely syntactic, and it runs before pass A because whether `a[i]` has type
//! `T` or `T | undefined` depends on the answer.

use super::*;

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
        for top in crate::loader::top_level(&program.body) {
            match top {
                crate::loader::Top::Fn(f) => {
                    if let Some(b) = &f.body {
                        for s in &b.statements {
                            self.bce_stmt(s);
                        }
                    }
                }
                crate::loader::Top::Class(c, _) => {
                    for el in &c.body.body {
                        if let ClassElement::MethodDefinition(m) = el {
                            if let Some(b) = &m.value.body {
                                for s in &b.statements {
                                    self.bce_stmt(s);
                                }
                            }
                        }
                    }
                }
                crate::loader::Top::Stmt(other) => self.bce_stmt(other),
            }
        }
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
        let Expression::StaticMemberExpression(len) = &test.right else { return None };
        if len.property.name.as_str() != "length" {
            return None;
        }
        let Expression::Identifier(arr_id) = &len.object else { return None };
        let arr = self.sym_of(arr_id)?;

        let Some(Expression::UpdateExpression(u)) = &s.update else { return None };
        let SimpleAssignmentTarget::AssignmentTargetIdentifier(uid) = &u.argument else {
            return None;
        };
        if self.sym_of(uid) != Some(iv) || u.operator != oxc_syntax::operator::UpdateOperator::Increment
        {
            return None;
        }

        // The body must not move the induction variable or resize the array.
        let mut eff = Effects { exempt: Some((iv, arr)), ..Effects::default() };
        self.collect_effects(&s.body, &mut eff);
        if eff.assigned.contains(&iv)
            || eff.assigned.contains(&arr)
            || eff.resized.contains(&arr)
            || eff.opaque_call
        {
            return None;
        }
        // A store at the induction variable into some *other* array cannot
        // grow that array once it is as long as this loop's bound. The array
        // has to be one nothing else in the body resizes, or the guard would
        // stop holding partway through.
        let mut guarded: Vec<SymbolId> = eff
            .at_iv
            .iter()
            .copied()
            .filter(|b| *b != arr && !eff.resized_elsewhere.contains(b) && !eff.assigned.contains(b))
            .collect();
        guarded.sort();
        Some(LoopFact { guarded, iv, bound_array: Some(arr), nonneg: true })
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
                    AssignmentTarget::ComputedMemberExpression(m) => {
                        // A store can extend the array, which changes `length`.
                        // The one that cannot is the store the fact under test
                        // already bounds: `a[i] = v` inside `i < a.length` is
                        // in range whenever the fact holds, so it leaves the
                        // length alone and the fact holds on the next turn too.
                        if let Expression::Identifier(id) = &m.object {
                            if let Some(s) = self.sym_of(id) {
                                if eff.indexed_at_iv(self, &m.expression) {
                                    eff.at_iv.insert(s);
                                } else {
                                    eff.resized_elsewhere.insert(s);
                                }
                                if !eff.bounded_store(self, s, &m.expression) {
                                    eff.resized.insert(s);
                                }
                            }
                        }
                        self.effects_expr(&m.expression, eff);
                    }
                    _ => {}
                }
                self.effects_expr(&a.right, eff);
            }
            Expression::UpdateExpression(u) => {
                if let SimpleAssignmentTarget::AssignmentTargetIdentifier(id) = &u.argument {
                    if let Some(s) = self.sym_of(id) {
                        eff.assigned.insert(s);
                    }
                }
            }
            Expression::CallExpression(c) => {
                if !self.harmless_call(c) {
                    eff.opaque_call = true;
                }
                if let Expression::StaticMemberExpression(m) = &c.callee {
                    let p = m.property.name.as_str();
                    if p == "push" || p == "pop" {
                        if let Expression::Identifier(id) = &m.object {
                            if let Some(s) = self.sym_of(id) {
                                eff.resized.insert(s);
                                eff.resized_elsewhere.insert(s);
                            }
                        }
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
                let fact = self.loop_fact(f);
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
                    self.loop_facts.push(fact);
                }
                self.bce_stmt(&f.body);
                if pushed {
                    self.loop_facts.pop();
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
        self.loop_facts
            .iter()
            .any(|f| f.iv == i && f.nonneg && f.bound_array == Some(a))
    }

    fn bce_expr(&mut self, e: &'a Expression<'a>) {
        match e {
            Expression::ComputedMemberExpression(m) => {
                if self.in_bounds(m) {
                    self.a.unchecked.insert(e.node_id());
                }
                self.bce_expr(&m.object);
                self.bce_expr(&m.expression);
            }
            Expression::AssignmentExpression(a) => {
                if let AssignmentTarget::ComputedMemberExpression(m) = &a.left {
                    if self.in_bounds(m) {
                        self.a.unchecked.insert(a.left.node_id());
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
