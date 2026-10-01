//! Building the graph over a file's syntax.
//!
//! A port of the flow half of `binder.go`, function for function: what is
//! `bindWhileStatement` there is `while_stmt` here. Where `tsc` reads a node's
//! parent, which oxc's syntax does not carry, the caller says what the parent
//! would have told it.

use oxc_ast::ast::*;
use oxc_syntax::node::NodeId;
use oxc_syntax::operator::{AssignmentOperator, BinaryOperator, LogicalOperator, UnaryOperator};

use super::{Flow, FlowId, Graph, Source, Target, UNREACHABLE};

/// The graph for one file: its top level and every function in it.
pub fn bind<'a>(program: &'a Program<'a>) -> Graph<'a> {
    let mut b = Binder {
        g: Graph::default(),
        current: UNREACHABLE,
        break_target: None,
        continue_target: None,
        return_target: None,
        exception_target: None,
        labels: Vec::new(),
        pending_labels: 0,
        effects: false,
        pre_switch: UNREACHABLE,
    };
    b.g.nodes.push(Flow::Unreachable);
    b.current = b.push(Flow::Start(None));
    b.statements(&program.body);
    b.g
}

struct Label<'a> {
    name: &'a str,
    brk: FlowId,
    cont: Option<FlowId>,
}

struct Binder<'a> {
    g: Graph<'a>,
    current: FlowId,
    break_target: Option<FlowId>,
    continue_target: Option<FlowId>,
    return_target: Option<FlowId>,
    exception_target: Option<FlowId>,
    labels: Vec<Label<'a>>,
    /// How many labels directly wrap the statement about to be bound, which
    /// a loop takes as the labels a `continue` may name it by.
    pending_labels: usize,
    /// Whether anything since this was last cleared changes what a reference
    /// may hold: an assignment, a call that may assert, a jump.
    effects: bool,
    pre_switch: FlowId,
}

/// The function bodies a container may have.
enum Body<'a> {
    Block(&'a FunctionBody<'a>),
    Expr(&'a Expression<'a>),
}

impl<'a> Binder<'a> {
    fn push(&mut self, f: Flow<'a>) -> FlowId {
        let id = self.g.nodes.len() as FlowId;
        self.g.nodes.push(f);
        id
    }

    fn branch(&mut self) -> FlowId {
        self.push(Flow::Branch(Vec::new()))
    }

    fn loop_label(&mut self) -> FlowId {
        self.push(Flow::Loop(Vec::new()))
    }

    fn add(&mut self, label: FlowId, antecedent: FlowId) {
        if antecedent == UNREACHABLE {
            return;
        }
        if let Flow::Branch(v) | Flow::Loop(v) = &mut self.g.nodes[label as usize]
            && !v.contains(&antecedent)
        {
            v.push(antecedent);
        }
    }

    fn antecedents(&self, label: FlowId) -> &[FlowId] {
        match &self.g.nodes[label as usize] {
            Flow::Branch(v) | Flow::Loop(v) => v,
            _ => &[],
        }
    }

    fn finish(&mut self, label: FlowId) -> FlowId {
        match self.antecedents(label) {
            [] => UNREACHABLE,
            [one] => *one,
            _ => label,
        }
    }

    fn condition(&mut self, positive: bool, prev: FlowId, test: Option<&'a Expression<'a>>, optional: bool) -> FlowId {
        if prev == UNREACHABLE {
            return prev;
        }
        let Some(test) = test else {
            return if positive { prev } else { UNREACHABLE };
        };
        if let Expression::BooleanLiteral(b) = test
            && b.value != positive
            && !optional
        {
            return UNREACHABLE;
        }
        if !optional && !narrowing(test) {
            return prev;
        }
        self.push(Flow::Cond { test, positive, optional, prev })
    }

    fn mutation(&mut self, target: Target<'a>, source: Source<'a>) {
        self.effects = true;
        let prev = self.current;
        let id = self.push(Flow::Assign { target, source, prev });
        if let Some(t) = self.exception_target {
            self.add(t, id);
        }
        self.current = id;
    }

    fn reference(&mut self, id: NodeId) {
        self.g.at.insert(id, self.current);
    }

    // ------------------------------------------------------------ containers

    /// A function's body in a graph of its own, or in the enclosing one for
    /// an immediately invoked function, which runs where it is written.
    fn function(&mut self, id: NodeId, params: &'a FormalParameters<'a>, body: Body<'a>, inline: bool) {
        let saved = (
            self.current,
            self.break_target.take(),
            self.continue_target.take(),
            self.return_target.take(),
            self.exception_target.take(),
            std::mem::take(&mut self.labels),
            self.effects,
        );
        self.g.created.insert(id, self.current);
        if !inline {
            self.current = self.push(Flow::Start(Some(id)));
        }
        if inline {
            self.return_target = Some(self.branch());
        }
        self.params(params);
        match body {
            Body::Block(b) => self.statements(&b.statements),
            Body::Expr(e) => self.expr(e),
        }
        if self.current != UNREACHABLE {
            self.g.ends.insert(id, self.current);
        }
        if let Some(r) = self.return_target {
            self.add(r, self.current);
            self.current = self.finish(r);
        }
        let end = self.current;
        let (current, brk, cont, ret, exc, labels, effects) = saved;
        self.current = if inline { end } else { current };
        self.break_target = brk;
        self.continue_target = cont;
        self.return_target = ret;
        self.exception_target = exc;
        self.labels = labels;
        self.effects = effects || inline;
    }

    fn params(&mut self, params: &'a FormalParameters<'a>) {
        for p in &params.items {
            if let Some(init) = &p.initializer {
                self.initializer(init);
            }
            self.pattern_defaults(&p.pattern);
        }
        if let Some(rest) = &params.rest {
            self.pattern_defaults(&rest.rest.argument);
        }
    }

    /// A default, which may or may not run: the path past it is both.
    fn initializer(&mut self, init: &'a Expression<'a>) {
        let entry = self.current;
        self.expr(init);
        if entry == UNREACHABLE || entry == self.current {
            return;
        }
        let exit = self.branch();
        self.add(exit, entry);
        self.add(exit, self.current);
        self.current = self.finish(exit);
    }

    /// The defaults and computed keys inside a binding pattern.
    fn pattern_defaults(&mut self, p: &'a BindingPattern<'a>) {
        match p {
            BindingPattern::BindingIdentifier(_) => {}
            BindingPattern::AssignmentPattern(a) => {
                self.initializer(&a.right);
                self.pattern_defaults(&a.left);
            }
            BindingPattern::ObjectPattern(o) => {
                for prop in &o.properties {
                    if let PropertyKey::StaticIdentifier(_) | PropertyKey::PrivateIdentifier(_) = &prop.key {
                    } else if let Some(k) = prop.key.as_expression() {
                        self.expr(k);
                    }
                    self.pattern_defaults(&prop.value);
                }
                if let Some(r) = &o.rest {
                    self.pattern_defaults(&r.argument);
                }
            }
            BindingPattern::ArrayPattern(a) => {
                for e in a.elements.iter().flatten() {
                    self.pattern_defaults(e);
                }
                if let Some(r) = &a.rest {
                    self.pattern_defaults(&r.argument);
                }
            }
        }
    }

    /// Every name a pattern binds, each an assignment.
    fn pattern_writes(&mut self, p: &'a BindingPattern<'a>, source: Source<'a>) {
        match p {
            BindingPattern::BindingIdentifier(id) => self.mutation(Target::Binding(id), source),
            BindingPattern::AssignmentPattern(a) => self.pattern_writes(&a.left, Source::Part),
            BindingPattern::ObjectPattern(o) => {
                for prop in &o.properties {
                    self.pattern_writes(&prop.value, Source::Part);
                }
                if let Some(r) = &o.rest {
                    self.pattern_writes(&r.argument, Source::Part);
                }
            }
            BindingPattern::ArrayPattern(a) => {
                for e in a.elements.iter().flatten() {
                    self.pattern_writes(e, Source::Part);
                }
                if let Some(r) = &a.rest {
                    self.pattern_writes(&r.argument, Source::Part);
                }
            }
        }
    }

    fn class(&mut self, c: &'a Class<'a>) {
        for d in &c.decorators {
            self.expr(&d.expression);
        }
        if let Some(h) = &c.heritage {
            self.expr(&h.expression);
        }
        for el in &c.body.body {
            match el {
                ClassElement::MethodDefinition(m) => {
                    if m.computed
                        && let Some(k) = m.key.as_expression()
                    {
                        self.expr(k);
                    }
                    self.function_node(&m.value, false);
                }
                ClassElement::PropertyDefinition(p) => {
                    if p.computed
                        && let Some(k) = p.key.as_expression()
                    {
                        self.expr(k);
                    }
                    if let Some(v) = &p.value {
                        self.initializer_container(v);
                    }
                }
                ClassElement::AccessorProperty(p) => {
                    if p.computed
                        && let Some(k) = p.key.as_expression()
                    {
                        self.expr(k);
                    }
                    if let Some(v) = &p.value {
                        self.initializer_container(v);
                    }
                }
                ClassElement::StaticBlock(s) => {
                    let saved_ret = self.return_target.take();
                    self.statements(&s.body);
                    self.return_target = saved_ret;
                }
                ClassElement::TSIndexSignature(_) => {}
            }
        }
    }

    /// A field's initialiser runs when an instance is made rather than where
    /// the class is written, so it starts a graph of its own, as `tsc`'s does.
    fn initializer_container(&mut self, v: &'a Expression<'a>) {
        let saved = self.current;
        self.current = self.push(Flow::Start(None));
        self.expr(v);
        self.current = saved;
    }

    fn function_node(&mut self, f: &'a Function<'a>, inline: bool) {
        if let Some(body) = &f.body {
            if f.is_declaration() {
                self.g.hoisted.insert(f.node_id());
            }
            self.function(f.node_id(), &f.params, Body::Block(body), inline);
        }
    }

    fn arrow(&mut self, a: &'a ArrowFunctionExpression<'a>, inline: bool) {
        let body = match &a.body {
            ArrowFunctionBody::FunctionBody(b) => Body::Block(b),
            other => match other.as_expression() {
                Some(e) => Body::Expr(e),
                None => return,
            },
        };
        self.function(a.node_id(), &a.params, body, inline);
    }

    // ------------------------------------------------------------ statements

    /// A statement list, its function declarations first: they are hoisted,
    /// so what they capture is what holds where the list starts.
    fn statements(&mut self, list: &'a [Statement<'a>]) {
        for s in list {
            if let Some(f) = hoisted(s) {
                self.function_node(f, false);
            }
        }
        for s in list {
            if hoisted(s).is_none() {
                self.stmt(s);
            }
        }
    }

    fn stmt(&mut self, s: &'a Statement<'a>) {
        let labels = std::mem::take(&mut self.pending_labels);
        match s {
            Statement::BlockStatement(b) => self.statements(&b.body),
            Statement::ExpressionStatement(e) => {
                self.expr(&e.expression);
                self.maybe_call(&e.expression);
            }
            Statement::IfStatement(i) => self.if_stmt(i),
            Statement::WhileStatement(w) => self.while_stmt(w, labels),
            Statement::DoWhileStatement(d) => self.do_stmt(d, labels),
            Statement::ForStatement(f) => self.for_stmt(f, labels),
            Statement::ForInStatement(f) => self.for_in_of(&f.left, &f.right, &f.body, labels),
            Statement::ForOfStatement(f) => self.for_in_of(&f.left, &f.right, &f.body, labels),
            Statement::ReturnStatement(r) => {
                if let Some(e) = &r.argument {
                    self.expr(e);
                }
                if let Some(t) = self.return_target {
                    self.add(t, self.current);
                }
                self.current = UNREACHABLE;
                self.effects = true;
            }
            Statement::ThrowStatement(t) => {
                self.expr(&t.argument);
                self.current = UNREACHABLE;
                self.effects = true;
            }
            Statement::BreakStatement(b) => {
                let target = match &b.label {
                    Some(l) => self.labels.iter().rev().find(|x| x.name == l.name.as_str()).map(|x| x.brk),
                    None => self.break_target,
                };
                self.jump(target);
            }
            Statement::ContinueStatement(c) => {
                let target = match &c.label {
                    Some(l) => self.labels.iter().rev().find(|x| x.name == l.name.as_str()).and_then(|x| x.cont),
                    None => self.continue_target,
                };
                self.jump(target);
            }
            Statement::TryStatement(t) => self.try_stmt(t),
            Statement::SwitchStatement(s) => self.switch_stmt(s),
            Statement::LabeledStatement(l) => self.labeled(l, labels),
            Statement::VariableDeclaration(d) => self.var_decl(d, false),
            Statement::FunctionDeclaration(f) => self.function_node(f, false),
            Statement::ClassDeclaration(c) => self.class(c),
            Statement::WithStatement(w) => {
                self.expr(&w.object);
                self.stmt(&w.body);
            }
            Statement::TSNamespaceDeclaration(n) => self.namespace(&n.body),
            Statement::TSEnumDeclaration(e) => {
                for m in &e.body.members {
                    if let Some(i) = &m.initializer {
                        self.expr(i);
                    }
                }
            }
            Statement::ExportDefaultDeclaration(d) => match &d.declaration {
                ExportDefaultDeclarationKind::FunctionDeclaration(f) => self.function_node(f, false),
                ExportDefaultDeclarationKind::ClassDeclaration(c) => self.class(c),
                ExportDefaultDeclarationKind::TSInterfaceDeclaration(_) => {}
                other => {
                    if let Some(e) = other.as_expression() {
                        self.expr(e);
                    }
                }
            },
            Statement::ExportDeclaration(d) => self.declaration(&d.declaration),
            Statement::TSExportAssignment(a) => self.expr(&a.expression),
            _ => {}
        }
    }

    fn declaration(&mut self, d: &'a Declaration<'a>) {
        match d {
            Declaration::VariableDeclaration(v) => self.var_decl(v, false),
            Declaration::FunctionDeclaration(f) => self.function_node(f, false),
            Declaration::ClassDeclaration(c) => self.class(c),
            Declaration::TSNamespaceDeclaration(n) => self.namespace(&n.body),
            Declaration::TSEnumDeclaration(e) => {
                for m in &e.body.members {
                    if let Some(i) = &m.initializer {
                        self.expr(i);
                    }
                }
            }
            _ => {}
        }
    }

    fn namespace(&mut self, body: &'a TSNamespaceDeclarationBody<'a>) {
        match body {
            TSNamespaceDeclarationBody::TSNamespaceDeclaration(n) => self.namespace(&n.body),
            TSNamespaceDeclarationBody::TSModuleBlock(b) => self.statements(&b.body),
        }
    }

    fn jump(&mut self, target: Option<FlowId>) {
        if let Some(t) = target {
            self.add(t, self.current);
            self.current = UNREACHABLE;
            self.effects = true;
        }
    }

    /// `assert(x)` and `obj.check(x)` as a statement may narrow what follows.
    fn maybe_call(&mut self, e: &'a Expression<'a>) {
        if let Expression::CallExpression(c) = e
            && !matches!(c.callee, Expression::Super(_))
            && dotted_name(&c.callee)
        {
            self.call_node(c);
        }
    }

    fn call_node(&mut self, c: &'a CallExpression<'a>) {
        if self.current == UNREACHABLE {
            return;
        }
        self.effects = true;
        let prev = self.current;
        self.current = self.push(Flow::Call { call: c, prev });
    }

    /// The labels directly wrapping a loop name it for `continue`.
    fn continue_label(&mut self, labels: usize, target: FlowId) -> FlowId {
        let n = self.labels.len();
        for l in &mut self.labels[n - labels.min(n)..] {
            l.cont = Some(target);
        }
        target
    }

    fn iterate(&mut self, body: &'a Statement<'a>, brk: FlowId, cont: FlowId) {
        let saved = (self.break_target.replace(brk), self.continue_target.replace(cont));
        self.stmt(body);
        self.break_target = saved.0;
        self.continue_target = saved.1;
    }

    fn while_stmt(&mut self, w: &'a WhileStatement<'a>, labels: usize) {
        let pre_while = self.loop_label();
        let pre_while = self.continue_label(labels, pre_while);
        let pre_body = self.branch();
        let post_while = self.branch();
        self.add(pre_while, self.current);
        self.current = pre_while;
        self.cond(&w.test, pre_body, post_while);
        self.current = self.finish(pre_body);
        self.iterate(&w.body, post_while, pre_while);
        self.add(pre_while, self.current);
        self.current = self.finish(post_while);
    }

    fn do_stmt(&mut self, d: &'a DoWhileStatement<'a>, labels: usize) {
        let pre_do = self.loop_label();
        let pre_condition = self.branch();
        let pre_condition = self.continue_label(labels, pre_condition);
        let post_do = self.branch();
        self.add(pre_do, self.current);
        self.current = pre_do;
        self.iterate(&d.body, post_do, pre_condition);
        self.add(pre_condition, self.current);
        self.current = self.finish(pre_condition);
        self.cond(&d.test, pre_do, post_do);
        self.current = self.finish(post_do);
    }

    fn for_stmt(&mut self, f: &'a ForStatement<'a>, labels: usize) {
        match &f.init {
            Some(ForStatementInit::VariableDeclaration(d)) => self.var_decl(d, false),
            Some(other) => {
                if let Some(e) = other.as_expression() {
                    self.expr(e);
                }
            }
            None => {}
        }
        if self.current == UNREACHABLE {
            if let Some(t) = &f.test {
                self.expr(t);
            }
            self.stmt(&f.body);
            if let Some(u) = &f.update {
                self.expr(u);
            }
            return;
        }
        let pre_loop = self.loop_label();
        let pre_loop = self.continue_label(labels, pre_loop);
        let pre_body = self.branch();
        let pre_update = self.branch();
        let post_loop = self.branch();
        self.add(pre_loop, self.current);
        self.current = pre_loop;
        match &f.test {
            Some(t) => self.cond(t, pre_body, post_loop),
            None => {
                let c = self.condition(true, self.current, None, false);
                self.add(pre_body, c);
            }
        }
        self.current = self.finish(pre_body);
        self.iterate(&f.body, post_loop, pre_update);
        self.add(pre_update, self.current);
        self.current = self.finish(pre_update);
        if let Some(u) = &f.update {
            self.expr(u);
        }
        self.add(pre_loop, self.current);
        self.current = self.finish(post_loop);
    }

    fn for_in_of(&mut self, left: &'a ForStatementLeft<'a>, right: &'a Expression<'a>, body: &'a Statement<'a>, labels: usize) {
        let pre_loop = self.loop_label();
        let pre_loop = self.continue_label(labels, pre_loop);
        let post_loop = self.branch();
        self.expr(right);
        self.add(pre_loop, self.current);
        self.current = pre_loop;
        self.add(post_loop, self.current);
        match left {
            ForStatementLeft::VariableDeclaration(d) => self.var_decl(d, true),
            other => {
                if let Some(t) = other.as_assignment_target() {
                    self.target_reads(t);
                    self.target_writes(t, Source::Part);
                }
            }
        }
        self.iterate(body, post_loop, pre_loop);
        self.add(pre_loop, self.current);
        self.current = self.finish(post_loop);
    }

    fn if_stmt(&mut self, i: &'a IfStatement<'a>) {
        let then_label = self.branch();
        let else_label = self.branch();
        let post_if = self.branch();
        self.cond(&i.test, then_label, else_label);
        self.current = self.finish(then_label);
        self.stmt(&i.consequent);
        self.add(post_if, self.current);
        self.current = self.finish(else_label);
        if let Some(a) = &i.alternate {
            self.stmt(a);
        }
        self.add(post_if, self.current);
        self.current = self.finish(post_if);
    }

    fn labeled(&mut self, l: &'a LabeledStatement<'a>, labels: usize) {
        let post = self.branch();
        self.labels.push(Label { name: l.label.name.as_str(), brk: post, cont: None });
        self.pending_labels = labels + 1;
        self.stmt(&l.body);
        self.pending_labels = 0;
        self.labels.pop();
        self.add(post, self.current);
        self.current = self.finish(post);
    }

    fn try_stmt(&mut self, t: &'a TryStatement<'a>) {
        let saved_return = self.return_target;
        let saved_exception = self.exception_target;
        let normal_exit = self.branch();
        let return_label = self.branch();
        let mut exception = self.branch();
        if t.finalizer.is_some() {
            self.return_target = Some(return_label);
        }
        self.add(exception, self.current);
        self.exception_target = Some(exception);
        self.statements(&t.block.body);
        self.add(normal_exit, self.current);
        if let Some(h) = &t.handler {
            self.current = self.finish(exception);
            exception = self.branch();
            self.add(exception, self.current);
            self.exception_target = Some(exception);
            if let Some(p) = &h.param {
                self.pattern_defaults(&p.pattern);
                self.pattern_writes(&p.pattern, Source::Part);
            }
            self.statements(&h.body.body);
            self.add(normal_exit, self.current);
        }
        self.return_target = saved_return;
        self.exception_target = saved_exception;
        let Some(finalizer) = &t.finalizer else {
            self.current = self.finish(normal_exit);
            return;
        };
        let mut all: Vec<FlowId> = self.antecedents(normal_exit).to_vec();
        for a in self.antecedents(exception).to_vec().into_iter().chain(self.antecedents(return_label).to_vec()) {
            if !all.contains(&a) {
                all.push(a);
            }
        }
        let finally_label = self.push(Flow::Branch(all));
        self.current = finally_label;
        self.statements(&finalizer.body);
        if self.current == UNREACHABLE {
            return;
        }
        let returns = self.antecedents(return_label).to_vec();
        if let Some(r) = self.return_target
            && !returns.is_empty()
        {
            let reduce = self.push(Flow::Reduce { target: finally_label, antecedents: returns, prev: self.current });
            self.add(r, reduce);
        }
        let exceptions = self.antecedents(exception).to_vec();
        if let Some(e) = self.exception_target
            && !exceptions.is_empty()
        {
            let reduce = self.push(Flow::Reduce { target: finally_label, antecedents: exceptions, prev: self.current });
            self.add(e, reduce);
        }
        let normal = self.antecedents(normal_exit).to_vec();
        self.current = if normal.is_empty() {
            UNREACHABLE
        } else {
            self.push(Flow::Reduce { target: finally_label, antecedents: normal, prev: self.current })
        };
    }

    fn switch_stmt(&mut self, s: &'a SwitchStatement<'a>) {
        let post_switch = self.branch();
        self.expr(&s.discriminant);
        let saved_break = self.break_target.replace(post_switch);
        let saved_pre = std::mem::replace(&mut self.pre_switch, self.current);
        self.case_block(s);
        self.add(post_switch, self.current);
        if !s.cases.iter().any(|c| c.test.is_none()) {
            let implicit = self.switch_clause(self.pre_switch, s, 0, 0);
            self.add(post_switch, implicit);
        }
        self.break_target = saved_break;
        self.pre_switch = saved_pre;
        self.current = self.finish(post_switch);
    }

    fn switch_clause(&mut self, prev: FlowId, stmt: &'a SwitchStatement<'a>, start: usize, end: usize) -> FlowId {
        if prev == UNREACHABLE {
            return prev;
        }
        self.push(Flow::Switch { stmt, start, end, prev })
    }

    fn case_block(&mut self, s: &'a SwitchStatement<'a>) {
        let narrowing_switch = matches!(&s.discriminant, Expression::BooleanLiteral(b) if b.value) || narrowing(&s.discriminant);
        let clauses = &s.cases;
        let mut fallthrough = UNREACHABLE;
        let mut i = 0;
        while i < clauses.len() {
            let start = i;
            while clauses[i].consequent.is_empty() && i + 1 < clauses.len() {
                if fallthrough == UNREACHABLE {
                    self.current = self.pre_switch;
                }
                self.case_test(&clauses[i]);
                i += 1;
            }
            let pre_case = self.branch();
            let pre_case_flow = if narrowing_switch {
                self.switch_clause(self.pre_switch, s, start, i + 1)
            } else {
                self.pre_switch
            };
            self.add(pre_case, pre_case_flow);
            self.add(pre_case, fallthrough);
            self.current = self.finish(pre_case);
            self.case_test(&clauses[i]);
            self.statements(&clauses[i].consequent);
            fallthrough = self.current;
            i += 1;
        }
    }

    fn case_test(&mut self, c: &'a SwitchCase<'a>) {
        if let Some(t) = &c.test {
            let saved = std::mem::replace(&mut self.current, self.pre_switch);
            self.expr(t);
            self.current = saved;
        }
    }

    fn var_decl(&mut self, d: &'a VariableDeclaration<'a>, in_loop_head: bool) {
        for decl in &d.declarations {
            // A `const` holding a test may stand for it in a later test, so
            // what the test reads is what reading the name reads.
            if d.kind == VariableDeclarationKind::Const
                && let BindingPattern::BindingIdentifier(id) = &decl.id
                && let Some(init) = &decl.init
                && matches!(
                    init.without_parentheses(),
                    Expression::BinaryExpression(_) | Expression::LogicalExpression(_) | Expression::UnaryExpression(_)
                )
                && let Some(sym) = id.symbol_id.get()
            {
                self.g.aliases.insert(sym, init);
            }
            if let Some(init) = &decl.init {
                self.expr(init);
            }
            self.pattern_defaults(&decl.id);
            if decl.init.is_some() || in_loop_head {
                let source = match (&decl.id, &decl.init) {
                    (BindingPattern::BindingIdentifier(_), Some(init)) => Source::Value(init),
                    _ => Source::Part,
                };
                self.pattern_writes(&decl.id, source);
            }
        }
    }

    // ----------------------------------------------------------- expressions

    /// A test whose two answers go to `t` and `f`.
    fn cond(&mut self, e: &'a Expression<'a>, t: FlowId, f: FlowId) {
        match e {
            Expression::ParenthesizedExpression(p) => return self.cond(&p.expression, t, f),
            Expression::UnaryExpression(u) if u.operator == UnaryOperator::LogicalNot => {
                return self.cond(&u.argument, f, t);
            }
            Expression::LogicalExpression(l) => return self.logical(l, t, f),
            Expression::AssignmentExpression(a) if logical_assignment(a.operator) => {
                return self.logical_assign(e, a, t, f);
            }
            Expression::ChainExpression(c) => return self.chain(c, e, t, f),
            _ => {}
        }
        self.expr(e);
        let yes = self.condition(true, self.current, Some(e), false);
        self.add(t, yes);
        let no = self.condition(false, self.current, Some(e), false);
        self.add(f, no);
    }

    fn logical(&mut self, l: &'a LogicalExpression<'a>, t: FlowId, f: FlowId) {
        let pre_right = self.branch();
        match l.operator {
            LogicalOperator::And => self.cond(&l.left, pre_right, f),
            LogicalOperator::Or => self.cond(&l.left, t, pre_right),
            LogicalOperator::Coalesce => self.optional_cond(&l.left, t, pre_right),
        }
        self.current = self.finish(pre_right);
        self.cond(&l.right, t, f);
    }

    /// The left of a `??`: present goes to `t`, absent to `f`.
    fn optional_cond(&mut self, e: &'a Expression<'a>, t: FlowId, f: FlowId) {
        self.expr(e);
        let yes = self.condition(true, self.current, Some(e), true);
        self.add(t, yes);
        let no = self.condition(false, self.current, Some(e), true);
        self.add(f, no);
    }

    fn logical_assign(&mut self, whole: &'a Expression<'a>, a: &'a AssignmentExpression<'a>, t: FlowId, f: FlowId) {
        let pre_right = self.branch();
        self.target_reads(&a.left);
        let target = a.left.as_simple_assignment_target().and_then(simple_assignment_target);
        let optional = a.operator == AssignmentOperator::LogicalNullish;
        // `&&=` stores where the left was truthy; `||=` and `??=` where it
        // was not, and the other answer is the expression's own.
        let (stores, skips) = if a.operator == AssignmentOperator::LogicalAnd { (true, false) } else { (false, true) };
        match target {
            Some(target) if self.current != UNREACHABLE => {
                let prev = self.current;
                let into_right = self.push(Flow::Tested { target, positive: stores, optional, prev });
                self.add(pre_right, into_right);
                let past = self.push(Flow::Tested { target, positive: skips, optional, prev });
                if skips {
                    self.add(t, past);
                } else {
                    self.add(f, past);
                }
            }
            _ => {
                self.add(pre_right, self.current);
                if skips {
                    self.add(t, self.current);
                } else {
                    self.add(f, self.current);
                }
            }
        }
        self.current = self.finish(pre_right);
        self.expr(&a.right);
        self.target_writes(&a.left, Source::Value(&a.right));
        let yes = self.condition(true, self.current, Some(whole), false);
        self.add(t, yes);
        let no = self.condition(false, self.current, Some(whole), false);
        self.add(f, no);
    }

    /// A construct that branches inside an expression, out of a test: both
    /// arms join after it, and where neither arm changed anything the path
    /// past it is the path into it.
    fn joined(&mut self, bind: impl FnOnce(&mut Self, FlowId)) {
        let post = self.branch();
        let saved = self.current;
        let saved_effects = std::mem::replace(&mut self.effects, false);
        bind(self, post);
        self.current = if self.effects { self.finish(post) } else { saved };
        self.effects |= saved_effects;
    }

    fn chain(&mut self, c: &'a ChainExpression<'a>, whole: &'a Expression<'a>, t: FlowId, f: FlowId) {
        self.reference(whole.node_id());
        self.chain_element(&c.expression, f);
        let yes = self.condition(true, self.current, Some(whole), false);
        self.add(t, yes);
        let no = self.condition(false, self.current, Some(whole), false);
        self.add(f, no);
    }

    /// One link of a chain; a `?.` sends an absent base to `short`.
    fn chain_element(&mut self, el: &'a ChainElement<'a>, short: FlowId) {
        match el {
            ChainElement::CallExpression(c) => self.chain_call(c, short),
            ChainElement::TSNonNullExpression(n) => self.chain_link(&n.expression, short),
            other => {
                if let Some(m) = other.as_member_expression() {
                    self.chain_member(m, short);
                }
            }
        }
    }

    fn chain_link(&mut self, e: &'a Expression<'a>, short: FlowId) {
        match e {
            Expression::CallExpression(c) => self.chain_call(c, short),
            Expression::TSNonNullExpression(n) => self.chain_link(&n.expression, short),
            other => match other.as_member_expression() {
                Some(m) => {
                    self.reference(other.node_id());
                    self.chain_member(m, short);
                }
                None => self.expr(other),
            },
        }
    }

    fn optional_base(&mut self, base: &'a Expression<'a>, short: FlowId) {
        let cont = self.branch();
        let yes = self.condition(true, self.current, Some(base), true);
        self.add(cont, yes);
        let no = self.condition(false, self.current, Some(base), true);
        self.add(short, no);
        self.current = self.finish(cont);
    }

    fn chain_member(&mut self, m: &'a MemberExpression<'a>, short: FlowId) {
        let object = m.object();
        self.chain_link(object, short);
        if m.optional() {
            self.optional_base(object, short);
        }
        if let MemberExpression::ComputedMemberExpression(c) = m {
            self.expr(&c.expression);
        }
    }

    fn chain_call(&mut self, c: &'a CallExpression<'a>, short: FlowId) {
        self.chain_link(&c.callee, short);
        if c.optional {
            self.optional_base(&c.callee, short);
        }
        self.arguments(&c.arguments);
    }

    fn arguments(&mut self, args: &'a [Argument<'a>]) {
        for a in args {
            match a {
                Argument::SpreadElement(s) => self.expr(&s.argument),
                other => {
                    if let Some(e) = other.as_expression() {
                        self.expr(e);
                    }
                }
            }
        }
    }

    fn expr(&mut self, e: &'a Expression<'a>) {
        match e {
            Expression::Identifier(id) => self.reference(id.node_id()),
            Expression::ThisExpression(t) => self.reference(t.node_id()),
            Expression::Super(s) => self.reference(s.node_id()),
            Expression::ParenthesizedExpression(p) => self.expr(&p.expression),
            Expression::TemplateLiteral(t) => {
                for x in &t.expressions {
                    self.expr(x);
                }
            }
            Expression::TaggedTemplateExpression(t) => {
                self.expr(&t.tag);
                for x in &t.quasi.expressions {
                    self.expr(x);
                }
            }
            Expression::ArrayExpression(a) => {
                for el in &a.elements {
                    match el {
                        ArrayExpressionElement::SpreadElement(s) => self.expr(&s.argument),
                        ArrayExpressionElement::Elision(_) => {}
                        other => {
                            if let Some(x) = other.as_expression() {
                                self.expr(x);
                            }
                        }
                    }
                }
            }
            Expression::ObjectExpression(o) => {
                for p in &o.properties {
                    match p {
                        ObjectPropertyKind::SpreadProperty(s) => self.expr(&s.argument),
                        ObjectPropertyKind::ObjectProperty(p) => {
                            if p.computed
                                && let Some(k) = p.key.as_expression()
                            {
                                self.expr(k);
                            }
                            self.expr(&p.value);
                        }
                    }
                }
            }
            Expression::ArrowFunctionExpression(a) => self.arrow(a, false),
            Expression::FunctionExpression(f) => self.function_node(f, false),
            Expression::ClassExpression(c) => self.class(c),
            Expression::AssignmentExpression(a) => self.assignment(e, a),
            Expression::AwaitExpression(a) => self.expr(&a.argument),
            Expression::YieldExpression(y) => {
                if let Some(a) = &y.argument {
                    self.expr(a);
                }
            }
            Expression::BinaryExpression(b) => {
                self.expr(&b.left);
                self.expr(&b.right);
            }
            Expression::PrivateInExpression(p) => self.expr(&p.right),
            Expression::LogicalExpression(l) => self.joined(|me, post| me.logical(l, post, post)),
            Expression::ConditionalExpression(c) => self.joined(|me, post| {
                let (yes, no) = (me.branch(), me.branch());
                me.cond(&c.test, yes, no);
                me.current = me.finish(yes);
                me.expr(&c.consequent);
                me.add(post, me.current);
                me.current = me.finish(no);
                me.expr(&c.alternate);
                me.add(post, me.current);
            }),
            Expression::ChainExpression(c) => self.joined(|me, post| me.chain(c, e, post, post)),
            Expression::CallExpression(c) => self.call(c),
            Expression::NewExpression(n) => {
                self.expr(&n.callee);
                self.arguments(&n.arguments);
            }
            Expression::ImportExpression(i) => {
                self.expr(&i.source);
                if let Some(o) = &i.options {
                    self.expr(o);
                }
            }
            Expression::SequenceExpression(s) => {
                for x in &s.expressions {
                    self.expr(x);
                    self.maybe_call(x);
                }
            }
            Expression::UnaryExpression(u) => {
                self.expr(&u.argument);
                if u.operator == UnaryOperator::Delete
                    && let Some(m) = u.argument.without_parentheses().as_member_expression()
                {
                    self.mutation(Target::Member(m), Source::Deleted);
                }
            }
            Expression::UpdateExpression(u) => {
                self.simple_reads(&u.argument);
                if let Some(t) = simple_assignment_target(&u.argument) {
                    self.mutation(t, Source::Computed);
                }
            }
            Expression::TSAsExpression(x) => self.expr(&x.expression),
            Expression::TSSatisfiesExpression(x) => self.expr(&x.expression),
            Expression::TSTypeAssertion(x) => self.expr(&x.expression),
            Expression::TSNonNullExpression(x) => self.expr(&x.expression),
            Expression::TSInstantiationExpression(x) => self.expr(&x.expression),
            Expression::V8IntrinsicExpression(v) => self.arguments(&v.arguments),
            other => {
                if let Some(m) = other.as_member_expression() {
                    self.reference(other.node_id());
                    self.expr(m.object());
                    if let MemberExpression::ComputedMemberExpression(c) = m {
                        self.expr(&c.expression);
                    }
                }
            }
        }
    }

    fn call(&mut self, c: &'a CallExpression<'a>) {
        let callee = c.callee.without_parentheses();
        match callee {
            Expression::FunctionExpression(f) if !f.r#async && !f.generator => {
                self.arguments(&c.arguments);
                self.function_node(f, true);
            }
            Expression::ArrowFunctionExpression(a) if !a.r#async => {
                self.arguments(&c.arguments);
                self.arrow(a, true);
            }
            _ => {
                self.expr(&c.callee);
                self.arguments(&c.arguments);
                if matches!(c.callee, Expression::Super(_)) {
                    self.call_node(c);
                }
            }
        }
    }

    fn assignment(&mut self, whole: &'a Expression<'a>, a: &'a AssignmentExpression<'a>) {
        if logical_assignment(a.operator) {
            self.joined(|me, post| me.logical_assign(whole, a, post, post));
            return;
        }
        if a.left.is_assignment_target_pattern() {
            self.target_reads(&a.left);
            self.expr(&a.right);
            self.target_writes(&a.left, Source::Part);
            return;
        }
        self.target_reads(&a.left);
        self.expr(&a.right);
        let source = if a.operator == AssignmentOperator::Assign { Source::Value(&a.right) } else { Source::Computed };
        self.target_writes(&a.left, source);
    }

    /// What an assignment target reads before it is written: the object of a
    /// member, a computed key, a default.
    fn target_reads(&mut self, t: &'a AssignmentTarget<'a>) {
        match t {
            AssignmentTarget::ArrayAssignmentTarget(a) => {
                for el in a.elements.iter().flatten() {
                    self.maybe_default_reads(el);
                }
                if let Some(r) = &a.rest {
                    self.target_reads(&r.target);
                }
            }
            AssignmentTarget::ObjectAssignmentTarget(o) => {
                for p in &o.properties {
                    match p {
                        AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(i) => {
                            self.reference(i.binding.node_id());
                            if let Some(init) = &i.init {
                                self.initializer(init);
                            }
                        }
                        AssignmentTargetProperty::AssignmentTargetPropertyProperty(p) => {
                            if p.computed
                                && let Some(k) = p.name.as_expression()
                            {
                                self.expr(k);
                            }
                            self.maybe_default_reads(&p.binding);
                        }
                    }
                }
                if let Some(r) = &o.rest {
                    self.target_reads(&r.target);
                }
            }
            other => {
                if let Some(s) = other.as_simple_assignment_target() {
                    self.simple_reads(s);
                }
            }
        }
    }

    fn maybe_default_reads(&mut self, el: &'a AssignmentTargetMaybeDefault<'a>) {
        match el {
            AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(d) => {
                self.target_reads(&d.binding);
                self.initializer(&d.init);
            }
            other => {
                if let Some(t) = other.as_assignment_target() {
                    self.target_reads(t);
                }
            }
        }
    }

    fn simple_reads(&mut self, s: &'a SimpleAssignmentTarget<'a>) {
        match s {
            SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => self.reference(id.node_id()),
            SimpleAssignmentTarget::TSAsExpression(x) => self.simple_target_reads(&x.expression),
            SimpleAssignmentTarget::TSSatisfiesExpression(x) => self.simple_target_reads(&x.expression),
            SimpleAssignmentTarget::TSNonNullExpression(x) => self.simple_target_reads(&x.expression),
            SimpleAssignmentTarget::TSTypeAssertion(x) => self.simple_target_reads(&x.expression),
            other => {
                if let Some(m) = other.as_member_expression() {
                    self.g.at.insert(member_id(m), self.current);
                    self.expr(m.object());
                    if let MemberExpression::ComputedMemberExpression(c) = m {
                        self.expr(&c.expression);
                    }
                }
            }
        }
    }

    /// The reads of an expression in target position: `x` in `x++`, the
    /// object of `o.k` in `o.k++`.
    fn simple_target_reads(&mut self, e: &'a Expression<'a>) {
        self.expr(e);
    }

    fn target_writes(&mut self, t: &'a AssignmentTarget<'a>, source: Source<'a>) {
        match t {
            AssignmentTarget::ArrayAssignmentTarget(a) => {
                for el in a.elements.iter().flatten() {
                    self.maybe_default_writes(el);
                }
                if let Some(r) = &a.rest {
                    self.target_writes(&r.target, Source::Part);
                }
            }
            AssignmentTarget::ObjectAssignmentTarget(o) => {
                for p in &o.properties {
                    match p {
                        AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(i) => {
                            self.mutation(Target::Name(&i.binding), Source::Part);
                        }
                        AssignmentTargetProperty::AssignmentTargetPropertyProperty(p) => {
                            self.maybe_default_writes(&p.binding);
                        }
                    }
                }
                if let Some(r) = &o.rest {
                    self.target_writes(&r.target, Source::Part);
                }
            }
            other => {
                if let Some(s) = other.as_simple_assignment_target()
                    && let Some(t) = simple_assignment_target(s)
                {
                    self.mutation(t, source);
                }
            }
        }
    }

    fn maybe_default_writes(&mut self, el: &'a AssignmentTargetMaybeDefault<'a>) {
        match el {
            AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(d) => self.target_writes(&d.binding, Source::Part),
            other => {
                if let Some(t) = other.as_assignment_target() {
                    self.target_writes(t, Source::Part);
                }
            }
        }
    }
}

fn hoisted<'a>(s: &'a Statement<'a>) -> Option<&'a Function<'a>> {
    match s {
        Statement::FunctionDeclaration(f) => Some(f),
        Statement::ExportDeclaration(d) => match &d.declaration {
            Declaration::FunctionDeclaration(f) => Some(f),
            _ => None,
        },
        _ => None,
    }
}

fn member_id(m: &MemberExpression<'_>) -> NodeId {
    match m {
        MemberExpression::ComputedMemberExpression(c) => c.node_id(),
        MemberExpression::StaticMemberExpression(s) => s.node_id(),
        MemberExpression::PrivateFieldExpression(p) => p.node_id(),
    }
}

fn logical_assignment(op: AssignmentOperator) -> bool {
    matches!(op, AssignmentOperator::LogicalAnd | AssignmentOperator::LogicalOr | AssignmentOperator::LogicalNullish)
}

/// What an expression in target position writes, where it names a place.
fn simple_target<'a>(e: &'a Expression<'a>) -> Option<Target<'a>> {
    match e.without_parentheses() {
        Expression::Identifier(id) => Some(Target::Name(id)),
        Expression::TSAsExpression(x) => simple_target(&x.expression),
        Expression::TSSatisfiesExpression(x) => simple_target(&x.expression),
        Expression::TSNonNullExpression(x) => simple_target(&x.expression),
        Expression::TSTypeAssertion(x) => simple_target(&x.expression),
        other => other.as_member_expression().map(Target::Member),
    }
}

fn simple_assignment_target<'a>(s: &'a SimpleAssignmentTarget<'a>) -> Option<Target<'a>> {
    match s {
        SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => Some(Target::Name(id)),
        SimpleAssignmentTarget::TSAsExpression(x) => simple_target(&x.expression),
        SimpleAssignmentTarget::TSSatisfiesExpression(x) => simple_target(&x.expression),
        SimpleAssignmentTarget::TSNonNullExpression(x) => simple_target(&x.expression),
        SimpleAssignmentTarget::TSTypeAssertion(x) => simple_target(&x.expression),
        other => other.as_member_expression().map(Target::Member),
    }
}

/// `a.b.c`, which a call statement through may be an assertion.
fn dotted_name(e: &Expression<'_>) -> bool {
    match e {
        Expression::Identifier(_) | Expression::ThisExpression(_) | Expression::Super(_) => true,
        Expression::StaticMemberExpression(m) => dotted_name(&m.object),
        Expression::ParenthesizedExpression(p) => dotted_name(&p.expression),
        _ => false,
    }
}

/// `isNarrowingExpression`: whether a test can say anything about a
/// reference.
fn narrowing(e: &Expression<'_>) -> bool {
    match e {
        Expression::Identifier(_) | Expression::ThisExpression(_) => true,
        Expression::StaticMemberExpression(_)
        | Expression::ComputedMemberExpression(_)
        | Expression::PrivateFieldExpression(_)
        | Expression::ChainExpression(_) => contains_narrowable_reference(e),
        Expression::CallExpression(c) => {
            c.arguments.iter().any(|a| a.as_expression().is_some_and(contains_narrowable_reference))
                || c.callee.as_member_expression().is_some_and(|m| contains_narrowable_reference(m.object()))
        }
        Expression::ParenthesizedExpression(p) => narrowing(&p.expression),
        Expression::TSNonNullExpression(n) => narrowing(&n.expression),
        Expression::UnaryExpression(u) => match u.operator {
            UnaryOperator::Typeof => narrowing(&u.argument),
            UnaryOperator::LogicalNot => narrowing(&u.argument),
            _ => false,
        },
        Expression::BinaryExpression(b) => match b.operator {
            BinaryOperator::Equality | BinaryOperator::Inequality | BinaryOperator::StrictEquality | BinaryOperator::StrictInequality => {
                let (l, r) = (b.left.without_parentheses(), b.right.without_parentheses());
                narrowable_operand(l)
                    || narrowable_operand(r)
                    || typeof_operands(r, l)
                    || typeof_operands(l, r)
                    || matches!(r, Expression::BooleanLiteral(_)) && narrowing(l)
                    || matches!(l, Expression::BooleanLiteral(_)) && narrowing(r)
            }
            BinaryOperator::Instanceof => narrowable_operand(&b.left),
            BinaryOperator::In => narrowing(&b.right),
            _ => false,
        },
        Expression::PrivateInExpression(p) => narrowing(&p.right),
        Expression::AssignmentExpression(a) => {
            matches!(
                a.operator,
                AssignmentOperator::Assign | AssignmentOperator::LogicalAnd | AssignmentOperator::LogicalOr | AssignmentOperator::LogicalNullish
            ) && a.left.as_simple_assignment_target().is_some()
        }
        Expression::SequenceExpression(s) => s.expressions.last().is_some_and(narrowing),
        _ => false,
    }
}

fn contains_narrowable_reference(e: &Expression<'_>) -> bool {
    if narrowable_reference(e) {
        return true;
    }
    match e {
        Expression::ChainExpression(c) => match &c.expression {
            ChainElement::CallExpression(call) => contains_narrowable_reference(&call.callee),
            ChainElement::TSNonNullExpression(n) => contains_narrowable_reference(&n.expression),
            other => other.as_member_expression().is_some_and(|m| contains_narrowable_reference(m.object())),
        },
        _ => e.as_member_expression().is_some_and(|m| m.optional() && contains_narrowable_reference(m.object())),
    }
}

fn narrowable_reference(e: &Expression<'_>) -> bool {
    match e {
        Expression::Identifier(_) | Expression::ThisExpression(_) | Expression::Super(_) | Expression::NewTarget(_) | Expression::ImportMeta(_) => true,
        Expression::StaticMemberExpression(m) => narrowable_reference(&m.object),
        Expression::PrivateFieldExpression(m) => narrowable_reference(&m.object),
        Expression::ParenthesizedExpression(p) => narrowable_reference(&p.expression),
        Expression::TSNonNullExpression(n) => narrowable_reference(&n.expression),
        Expression::ComputedMemberExpression(m) => {
            matches!(m.expression.without_parentheses(), Expression::StringLiteral(_) | Expression::NumericLiteral(_) | Expression::TemplateLiteral(_))
                || entity_name(&m.expression) && narrowable_reference(&m.object)
        }
        Expression::SequenceExpression(s) => s.expressions.last().is_some_and(narrowable_reference),
        Expression::AssignmentExpression(a) => a.left.as_simple_assignment_target().is_some(),
        _ => false,
    }
}

fn entity_name(e: &Expression<'_>) -> bool {
    match e {
        Expression::Identifier(_) => true,
        Expression::StaticMemberExpression(m) => entity_name(&m.object),
        _ => false,
    }
}

fn narrowable_operand(e: &Expression<'_>) -> bool {
    match e {
        Expression::ParenthesizedExpression(p) => narrowable_operand(&p.expression),
        Expression::AssignmentExpression(a) if a.operator == AssignmentOperator::Assign => {
            a.left.as_simple_assignment_target().is_some()
        }
        Expression::SequenceExpression(s) => s.expressions.last().is_some_and(narrowable_operand),
        _ => contains_narrowable_reference(e),
    }
}

fn typeof_operands(a: &Expression<'_>, b: &Expression<'_>) -> bool {
    matches!(a, Expression::UnaryExpression(u) if u.operator == UnaryOperator::Typeof && narrowable_operand(&u.argument))
        && matches!(b, Expression::StringLiteral(_) | Expression::TemplateLiteral(_))
}
