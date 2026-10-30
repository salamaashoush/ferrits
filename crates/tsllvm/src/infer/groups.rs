//! Objects that only reach each other, and so die together.
//!
//! The escape pass asks of one object whether anything outlives the frame
//! that made it, and a request and a response that point at each other answer
//! yes for both: each is stored into the other, and the listener closures over
//! both are stored into their tables. Neither is reachable from anything else,
//! though, and once the call that built them returns, nothing can reach any of
//! them. Counting cannot free such a group, the cycles keep every count above
//! zero, so the cycle collector walks every member of it once per call.
//!
//! This pass asks the question of the group instead. A body is read as a
//! graph of which value holds which: a field store, a container's `push` or
//! `set`, a constructor or a method keeping an argument in its receiver, a
//! closure capturing a local. Anything that reaches a global, a parameter, a
//! `return`, a `throw` or a callee that is not read has left, and so has
//! everything held by something that left. What is left is a set of groups
//! nothing outside holds. The objects a group's own `const x = new C(...)`
//! built go in the frame, and a frame object's count is never counted, so a
//! cycle through one holds nothing: when the frame lets go of what its objects
//! hold, counting frees the rest of the group on its own.
//!
//! The walk is flow-insensitive and takes the conservative answer for every
//! form it does not model, which is what makes adding a form to it safe.

use oxc_ast_visit::Visit;
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use super::escape::{Callable, Summaries, ctor_key, suspends};
use super::*;

/// What a body does with the references it is handed, as this pass reads it.
#[derive(Clone, Default, PartialEq)]
pub(super) struct Holds {
    /// The receiver is held by something that outlives the call.
    keeps_this: bool,
    /// Argument `i` is held by something that outlives the call and is not
    /// the receiver. An index past the end is `true`.
    keeps: Vec<bool>,
    /// Argument `i` is held by the receiver, or by something the receiver
    /// holds: `push` into a list `this` keeps.
    into_this: Vec<bool>,
    /// Argument `i` holds the receiver: `child.parent = this`.
    holds_this: Vec<bool>,
    /// The answer may be the receiver or something it holds.
    answers_this: bool,
    /// The body leaves the receiver held by objects that hold each other,
    /// which can outlive whatever frame the receiver is in.
    cyclic: bool,
    /// The answer may be argument `i` or something it holds.
    answers: Vec<bool>,
}

impl Holds {
    fn unknown() -> Holds {
        Holds { keeps_this: true, ..Holds::default() }
    }
    fn keeps(&self, i: usize) -> bool {
        self.keeps.get(i).copied().unwrap_or(true)
    }
    fn flag(v: &[bool], i: usize) -> bool {
        v.get(i).copied().unwrap_or(false)
    }
    fn join(&mut self, o: &Holds) {
        self.keeps_this |= o.keeps_this;
        self.cyclic |= o.cyclic;
        self.answers_this |= o.answers_this;
        for (mine, theirs) in [
            (&mut self.keeps, &o.keeps),
            (&mut self.into_this, &o.into_this),
            (&mut self.holds_this, &o.holds_this),
            (&mut self.answers, &o.answers),
        ] {
            if mine.len() < theirs.len() {
                mine.resize(theirs.len(), false);
            }
            for (m, t) in mine.iter_mut().zip(theirs) {
                *m |= *t;
            }
        }
    }
}

pub(super) type HoldSums = HashMap<String, Holds>;

/// A value the walk follows: something a body was handed, or something it
/// built (an object, an array, a closure), and the one sink everything that
/// leaves ends in.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
enum Node {
    Param(usize),
    This,
    Made(NodeId),
    Out,
}

struct Walk<'x, 'a> {
    inf: &'x Infer<'a>,
    holds: &'x HoldSums,
    sums: &'x Summaries,
    /// Parameters, by the symbol each binds, where a summary is being read.
    params: HashMap<SymbolId, usize>,
    /// Whether `this` is the receiver the summary is about. Elsewhere it is
    /// something that outlives the call, which is what a store into it means.
    this: bool,
    /// The class whose constructor or method this is, for `super(...)`.
    class: Option<String>,
    /// The locals of the body, and what each may name. A local is never a
    /// value of its own: whatever is written to it, it is one of those.
    alias: HashMap<SymbolId, Vec<Node>>,
    /// The loop each local was declared in, and each allocation made in.
    declared_in: HashMap<SymbolId, Option<u32>>,
    made_in: HashMap<NodeId, Option<u32>>,
    /// Each loop's enclosing loop.
    loop_parent: HashMap<u32, Option<u32>>,
    loops: Vec<u32>,
    /// `held` is reachable from `holder`.
    edges: Vec<(Node, Node)>,
    /// What each `return` may answer.
    answers: Vec<Node>,
    /// The `const x = new C(...)` this body binds, by the `new`: the
    /// allocations that can be frame objects.
    roots: Vec<(NodeId, SymbolId)>,
    /// Allocations a local declared outside their loop names, which an
    /// iteration's frame cannot hold: the next iteration reuses it.
    outlives_loop: HashSet<NodeId>,
    /// Values a callee left held by objects that hold each other.
    cyclic: HashSet<Node>,
}

impl<'x, 'a> Walk<'x, 'a> {
    fn new(inf: &'x Infer<'a>, holds: &'x HoldSums, sums: &'x Summaries) -> Self {
        Walk {
            inf,
            holds,
            sums,
            params: HashMap::default(),
            this: false,
            class: None,
            alias: HashMap::default(),
            declared_in: HashMap::default(),
            made_in: HashMap::default(),
            loop_parent: HashMap::default(),
            loops: Vec::new(),
            edges: Vec::new(),
            answers: Vec::new(),
            roots: Vec::new(),
            outlives_loop: HashSet::default(),
            cyclic: HashSet::default(),
        }
    }

    /// Walks `body` until what each local may name stops growing.
    ///
    /// A local's aliases are everything ever written to it, wherever that
    /// write sits: `x.prev = tail` at the top of a loop reads the `tail`
    /// the bottom of the last iteration wrote. Each pass starts from the
    /// aliases the last one found and records its holds afresh.
    fn settle(&mut self, mut body: impl FnMut(&mut Self)) {
        for _ in 0..16 {
            let before: usize = self.alias.values().map(Vec::len).sum();
            self.edges.clear();
            self.answers.clear();
            self.roots.clear();
            self.outlives_loop.clear();
            self.cyclic.clear();
            body(self);
            for v in self.alias.values_mut() {
                v.sort_unstable();
                v.dedup();
            }
            let after: usize = self.alias.values().map(Vec::len).sum();
            if after == before {
                return;
            }
        }
        // Not settled: everything a local names has left.
        let all: Vec<Node> = self.alias.values().flatten().copied().collect();
        self.leave(&all);
    }

    fn here(&self) -> Option<u32> {
        self.loops.last().copied()
    }

    /// A value holding itself is kept: one allocation site in a loop is
    /// every object it makes, and `x.prev = tail` links them to each other.
    fn hold(&mut self, held: &[Node], holder: Node) {
        for &h in held {
            self.edges.push((h, holder));
        }
    }

    fn hold_all(&mut self, held: &[Node], holders: &[Node]) {
        if holders.is_empty() {
            self.hold(held, Node::Out);
            return;
        }
        for &holder in holders {
            self.hold(held, holder);
        }
    }

    fn leave(&mut self, held: &[Node]) {
        self.hold(held, Node::Out);
    }

    fn made(&mut self, id: NodeId) -> Node {
        self.made_in.insert(id, self.here());
        Node::Made(id)
    }

    /// Every followed value a subtree names has left, for syntax this walk
    /// does not model.
    fn leave_mentions(&mut self, walk: impl FnOnce(&mut Names<'_, 'a>)) {
        let mut names = Names { inf: self.inf, out: Vec::new(), this: false };
        walk(&mut names);
        let mut gone: Vec<Node> = Vec::new();
        for s in names.out {
            gone.extend(self.of_sym(s));
        }
        if names.this && self.this {
            gone.push(Node::This);
        }
        self.leave(&gone);
    }

    fn of_sym(&self, s: SymbolId) -> Vec<Node> {
        if let Some(&i) = self.params.get(&s) {
            return vec![Node::Param(i)];
        }
        self.alias.get(&s).cloned().unwrap_or_default()
    }

    /// Whether a value of this type can hold a reference back to anything,
    /// which is what makes a read of it part of what it was read out of.
    fn holds_refs(&self, node: NodeId) -> bool {
        crate::mir::rc_managed(&self.inf.ty_at(node))
    }

    // ---------------------------------------------------------- statements

    fn stmts(&mut self, stmts: &'a [Statement<'a>]) {
        for s in stmts {
            self.stmt(s);
        }
    }

    fn in_loop(&mut self, at: Span, body: impl FnOnce(&mut Self)) {
        let id = at.start;
        self.loop_parent.insert(id, self.here());
        self.loops.push(id);
        body(self);
        self.loops.pop();
    }

    fn stmt(&mut self, s: &'a Statement<'a>) {
        match s {
            Statement::VariableDeclaration(d) => self.declaration(d),
            Statement::ExpressionStatement(e) => {
                self.value(&e.expression);
            }
            Statement::ReturnStatement(r) => {
                if let Some(e) = &r.argument {
                    let v = self.value(e);
                    self.answers.extend(v);
                }
            }
            Statement::ThrowStatement(t) => {
                let v = self.value(&t.argument);
                self.leave(&v);
            }
            Statement::BlockStatement(b) => self.stmts(&b.body),
            Statement::IfStatement(i) => {
                self.value(&i.test);
                self.stmt(&i.consequent);
                if let Some(a) = &i.alternate {
                    self.stmt(a);
                }
            }
            Statement::WhileStatement(w) => self.in_loop(w.span, |me| {
                me.value(&w.test);
                me.stmt(&w.body);
            }),
            Statement::DoWhileStatement(w) => self.in_loop(w.span, |me| {
                me.stmt(&w.body);
                me.value(&w.test);
            }),
            Statement::ForStatement(f) => {
                match &f.init {
                    Some(ForStatementInit::VariableDeclaration(d)) => self.declaration(d),
                    Some(init) => {
                        if let Some(e) = init.as_expression() {
                            self.value(e);
                        }
                    }
                    None => {}
                }
                self.in_loop(f.span, |me| {
                    if let Some(t) = &f.test {
                        me.value(t);
                    }
                    if let Some(u) = &f.update {
                        me.value(u);
                    }
                    me.stmt(&f.body);
                });
            }
            Statement::ForOfStatement(f) => {
                let items = self.value(&f.right);
                self.in_loop(f.span, |me| {
                    me.bind_left(&f.left, items);
                    me.stmt(&f.body);
                });
            }
            Statement::ForInStatement(f) => {
                self.value(&f.right);
                self.in_loop(f.span, |me| {
                    me.bind_left(&f.left, Vec::new());
                    me.stmt(&f.body);
                });
            }
            Statement::LabeledStatement(l) => self.stmt(&l.body),
            Statement::SwitchStatement(s) => {
                self.value(&s.discriminant);
                for c in &s.cases {
                    if let Some(t) = &c.test {
                        self.value(t);
                    }
                    self.stmts(&c.consequent);
                }
            }
            Statement::TryStatement(t) => {
                self.stmts(&t.block.body);
                if let Some(h) = &t.handler {
                    // What the `catch` binds is whatever was thrown, which
                    // has left already.
                    self.stmts(&h.body.body);
                }
                if let Some(f) = &t.finalizer {
                    self.stmts(&f.body);
                }
            }
            Statement::BreakStatement(_)
            | Statement::ContinueStatement(_)
            | Statement::EmptyStatement(_)
            | Statement::DebuggerStatement(_) => {}
            other => self.leave_mentions(|v| v.visit_statement(other)),
        }
    }

    fn bind_left(&mut self, left: &'a ForStatementLeft<'a>, items: Vec<Node>) {
        match left {
            ForStatementLeft::VariableDeclaration(d) => {
                for x in &d.declarations {
                    match &x.id {
                        BindingPattern::BindingIdentifier(id) => {
                            if let Some(s) = self.inf.binding_sym(id) {
                                self.declared_in.insert(s, self.here());
                                self.alias.entry(s).or_default().extend(items.iter().copied());
                            }
                        }
                        _ => self.leave(&items),
                    }
                }
            }
            other => {
                self.leave(&items);
                self.leave_mentions(|v| v.visit_for_statement_left(other));
            }
        }
    }

    fn declaration(&mut self, d: &'a VariableDeclaration<'a>) {
        for x in &d.declarations {
            let v = match &x.init {
                Some(init) => self.value(init),
                None => Vec::new(),
            };
            let BindingPattern::BindingIdentifier(id) = &x.id else {
                self.leave(&v);
                continue;
            };
            let Some(s) = self.inf.binding_sym(id) else {
                self.leave(&v);
                continue;
            };
            self.declared_in.insert(s, self.here());
            if d.kind == VariableDeclarationKind::Const
                && let Some(Expression::NewExpression(n)) = x.init.as_ref().map(|e| e.without_parentheses())
                && let Some(class) = self.inf.new_class_name(n)
                && !self.inf.ctor_keeps_this(&class, self.sums)
            {
                self.roots.push((n.node_id(), s));
            }
            self.alias.entry(s).or_default().extend(v);
        }
    }

    // --------------------------------------------------------- expressions

    /// Walks an expression and answers what its value may be.
    fn value(&mut self, e: &'a Expression<'a>) -> Vec<Node> {
        match e {
            Expression::Identifier(id) => match self.inf.sym_of(id) {
                Some(s) => self.of_sym(self.inf.a.aliased(s)),
                None => Vec::new(),
            },
            Expression::ThisExpression(_) => {
                if self.this {
                    vec![Node::This]
                } else {
                    // A receiver this body was not asked about outlives it.
                    vec![Node::Out]
                }
            }
            Expression::ParenthesizedExpression(p) => self.value(&p.expression),
            Expression::TSAsExpression(p) => self.value(&p.expression),
            Expression::TSSatisfiesExpression(p) => self.value(&p.expression),
            Expression::TSNonNullExpression(p) => self.value(&p.expression),
            Expression::TSInstantiationExpression(p) => self.value(&p.expression),
            Expression::StaticMemberExpression(m) => {
                let of = self.value(&m.object);
                if self.is_accessor(&m.object, m.property.name.as_str()) {
                    self.leave(&of);
                    return Vec::new();
                }
                if self.holds_refs(e.node_id()) { of } else { Vec::new() }
            }
            Expression::PrivateFieldExpression(p) => {
                let of = self.value(&p.object);
                if self.is_accessor(&p.object, &format!("#{}", p.field.name)) {
                    self.leave(&of);
                    return Vec::new();
                }
                if self.holds_refs(e.node_id()) { of } else { Vec::new() }
            }
            Expression::ComputedMemberExpression(m) => {
                let of = self.value(&m.object);
                self.value(&m.expression);
                if self.holds_refs(e.node_id()) { of } else { Vec::new() }
            }
            Expression::AssignmentExpression(a) => self.assignment(a),
            Expression::CallExpression(c) => self.call(c),
            Expression::NewExpression(n) => self.new_expr(n),
            Expression::ArrowFunctionExpression(a) => self.arrow(a),
            Expression::FunctionExpression(f) => {
                // A function has a `this` of its own, so only the names it
                // captures are held by it. Its body is read as part of this
                // one, which is conservative about what it does with them.
                let node = self.made(e.node_id());
                let captured = self.captures(|v| v.visit_function(f, oxc_syntax::scope::ScopeFlags::Function), false);
                self.hold(&captured, node);
                if let Some(b) = &f.body {
                    let saved_this = self.this;
                    self.this = false;
                    let saved = std::mem::take(&mut self.answers);
                    self.stmts(&b.statements);
                    self.answers = saved;
                    self.this = saved_this;
                }
                if f.r#async || f.generator {
                    self.leave(&captured);
                }
                vec![node]
            }
            Expression::ArrayExpression(a) => {
                let node = self.made(e.node_id());
                for x in &a.elements {
                    match x.as_expression() {
                        Some(x) => {
                            let v = self.value(x);
                            self.hold(&v, node);
                        }
                        None => self.leave_mentions(|w| w.visit_array_expression_element(x)),
                    }
                }
                vec![node]
            }
            Expression::ObjectExpression(o) => {
                let node = self.made(e.node_id());
                for p in &o.properties {
                    match p {
                        ObjectPropertyKind::ObjectProperty(p) if !p.computed && p.kind == PropertyKind::Init => {
                            let v = self.value(&p.value);
                            self.hold(&v, node);
                        }
                        other => self.leave_mentions(|w| w.visit_object_property_kind(other)),
                    }
                }
                vec![node]
            }
            Expression::BinaryExpression(b) => {
                let l = self.value(&b.left);
                let r = self.value(&b.right);
                // Every operator but a comparison may reach a `valueOf` or a
                // `toString`, which is a call this walk does not read.
                if !super::escape::compares(b.operator) {
                    self.leave(&l);
                    self.leave(&r);
                }
                Vec::new()
            }
            Expression::LogicalExpression(b) => {
                let mut v = self.value(&b.left);
                v.extend(self.value(&b.right));
                v
            }
            Expression::ConditionalExpression(c) => {
                self.value(&c.test);
                let mut v = self.value(&c.consequent);
                v.extend(self.value(&c.alternate));
                v
            }
            Expression::UnaryExpression(u) => {
                self.value(&u.argument);
                Vec::new()
            }
            Expression::UpdateExpression(u) => {
                self.leave_mentions(|w| w.visit_simple_assignment_target(&u.argument));
                Vec::new()
            }
            Expression::SequenceExpression(s) => {
                let mut last = Vec::new();
                for x in &s.expressions {
                    last = self.value(x);
                }
                last
            }
            Expression::TemplateLiteral(t) => {
                for x in &t.expressions {
                    let v = self.value(x);
                    self.leave(&v);
                }
                Vec::new()
            }
            Expression::ChainExpression(c) => match &c.expression {
                ChainElement::CallExpression(x) => self.call(x),
                ChainElement::StaticMemberExpression(m) => {
                    let of = self.value(&m.object);
                    if self.is_accessor(&m.object, m.property.name.as_str()) {
                        self.leave(&of);
                        return Vec::new();
                    }
                    if self.holds_refs(e.node_id()) { of } else { Vec::new() }
                }
                ChainElement::ComputedMemberExpression(m) => {
                    let of = self.value(&m.object);
                    self.value(&m.expression);
                    if self.holds_refs(e.node_id()) { of } else { Vec::new() }
                }
                other => {
                    self.leave_mentions(|w| w.visit_chain_element(other));
                    Vec::new()
                }
            },
            Expression::BooleanLiteral(_)
            | Expression::NullLiteral(_)
            | Expression::NumericLiteral(_)
            | Expression::BigIntLiteral(_)
            | Expression::RegExpLiteral(_)
            | Expression::StringLiteral(_)
            | Expression::ImportMeta(_)
            | Expression::NewTarget(_) => Vec::new(),
            other => {
                self.leave_mentions(|w| w.visit_expression(other));
                Vec::new()
            }
        }
    }

    fn is_accessor(&self, object: &Expression<'a>, name: &str) -> bool {
        let Ty::Class(c) = self.inf.ty_at(object.node_id()).inner().clone() else { return false };
        let mut cur = Some(c);
        while let Some(k) = cur {
            let Some(info) = self.inf.a.classes.get(&k) else { return true };
            if info.getters.contains_key(name) || info.setters.contains_key(name) {
                return true;
            }
            cur = info.base.clone();
        }
        false
    }

    fn assignment(&mut self, a: &'a AssignmentExpression<'a>) -> Vec<Node> {
        let v = self.value(&a.right);
        match &a.left {
            AssignmentTarget::AssignmentTargetIdentifier(id) => {
                let target = self.inf.sym_of(id).map(|s| self.inf.a.aliased(s));
                match target {
                    Some(s) if self.alias.contains_key(&s) || self.declared_in.contains_key(&s) => {
                        // A local written outside the loop it was declared
                        // in names what an iteration made after that
                        // iteration has gone.
                        let decl = self.declared_in.get(&s).copied().flatten();
                        for n in &v {
                            if let Node::Made(id) = n
                                && !self.within(self.made_in.get(id).copied().flatten(), decl)
                            {
                                self.outlives_loop.insert(*id);
                            }
                        }
                        self.alias.entry(s).or_default().extend(v.iter().copied());
                    }
                    // A parameter written, a module binding, or a variable
                    // of an enclosing function: something that outlives
                    // this walk.
                    _ => self.leave(&v),
                }
            }
            AssignmentTarget::StaticMemberExpression(m) => {
                let into = self.value(&m.object);
                if self.is_accessor(&m.object, m.property.name.as_str()) {
                    self.leave(&into);
                    self.leave(&v);
                } else {
                    self.hold_all(&v, &into);
                }
            }
            AssignmentTarget::PrivateFieldExpression(p) => {
                let into = self.value(&p.object);
                if self.is_accessor(&p.object, &format!("#{}", p.field.name)) {
                    self.leave(&into);
                    self.leave(&v);
                } else {
                    self.hold_all(&v, &into);
                }
            }
            AssignmentTarget::ComputedMemberExpression(m) => {
                let into = self.value(&m.object);
                self.value(&m.expression);
                self.hold_all(&v, &into);
            }
            other => {
                self.leave(&v);
                self.leave_mentions(|w| w.visit_assignment_target(other));
            }
        }
        v
    }

    /// Whether loop `inner` is `outer` or inside it. No loop is outside all.
    fn within(&self, inner: Option<u32>, outer: Option<u32>) -> bool {
        let Some(outer) = outer else { return true };
        let mut cur = inner;
        while let Some(l) = cur {
            if l == outer {
                return true;
            }
            cur = self.loop_parent.get(&l).copied().flatten();
        }
        false
    }

    fn arrow(&mut self, a: &'a ArrowFunctionExpression<'a>) -> Vec<Node> {
        let node = self.made(a.node_id());
        let captured = self.captures(|v| v.visit_arrow_function_expression(a), true);
        self.hold(&captured, node);
        // The body runs whenever the closure is called, and what it does
        // with what it captured is read here once.
        let saved = std::mem::take(&mut self.answers);
        match &a.body {
            ArrowFunctionBody::FunctionBody(b) => self.stmts(&b.statements),
            other => {
                if let Some(e) = other.as_expression() {
                    self.value(e);
                }
            }
        }
        self.answers = saved;
        if a.r#async {
            self.leave(&captured);
        }
        vec![node]
    }

    /// What a closure names of this walk's values.
    fn captures(&mut self, walk: impl FnOnce(&mut Names<'_, 'a>), arrow: bool) -> Vec<Node> {
        let mut names = Names { inf: self.inf, out: Vec::new(), this: false };
        walk(&mut names);
        let mut v: Vec<Node> = Vec::new();
        for s in names.out {
            v.extend(self.of_sym(s));
        }
        if arrow && names.this {
            v.push(if self.this { Node::This } else { Node::Out });
        }
        v
    }

    fn new_expr(&mut self, n: &'a NewExpression<'a>) -> Vec<Node> {
        let node = self.made(n.node_id());
        let mut args: Vec<Vec<Node>> = Vec::new();
        for a in &n.arguments {
            match a.as_expression() {
                Some(x) => args.push(self.value(x)),
                None => {
                    self.leave_mentions(|w| w.visit_argument(a));
                    args.push(Vec::new());
                }
            }
        }
        let class = self.inf.new_class_name(n);
        let h = class.as_ref().map(|c| self.ctor_holds(c)).unwrap_or_else(Holds::unknown);
        if h.keeps_this {
            self.leave(&[node]);
        }
        if h.cyclic {
            self.cyclic.insert(node);
        }
        for (i, v) in args.iter().enumerate() {
            self.apply_arg(&h, i, v, &[node]);
        }
        vec![node]
    }

    /// A constructor's summary, its bases' included: `super(...)` is read as
    /// the call it is, so the class's own body already joined its base's.
    fn ctor_holds(&self, class: &str) -> Holds {
        self.holds.get(&ctor_key(class)).cloned().unwrap_or_else(Holds::unknown)
    }

    fn apply_arg(&mut self, h: &Holds, i: usize, v: &[Node], receiver: &[Node]) {
        if h.keeps(i) {
            self.leave(v);
        }
        if Holds::flag(&h.into_this, i) {
            self.hold_all(v, receiver);
        }
        if Holds::flag(&h.holds_this, i) {
            for &holder in v {
                self.hold(receiver, holder);
            }
            if v.is_empty() {
                self.leave(receiver);
            }
        }
    }

    fn call(&mut self, c: &'a CallExpression<'a>) -> Vec<Node> {
        let spread = c.arguments.iter().any(|a| a.as_expression().is_none());
        let mut args: Vec<Vec<Node>> = Vec::new();
        for a in &c.arguments {
            match a.as_expression() {
                Some(x) => args.push(self.value(x)),
                None => {
                    self.leave_mentions(|w| w.visit_argument(a));
                    args.push(Vec::new());
                }
            }
        }
        if spread {
            for v in &args {
                self.leave(v);
            }
            self.leave_mentions(|w| w.visit_expression(&c.callee));
            return Vec::new();
        }
        match &c.callee {
            Expression::Super(_) => {
                // The base's constructor, run on the object being built.
                let base = self.this_class_base();
                let h = base.as_deref().map(|b| self.ctor_holds(b)).unwrap_or_else(Holds::unknown);
                let recv = if self.this { vec![Node::This] } else { vec![Node::Out] };
                if h.keeps_this {
                    self.leave(&recv);
                }
                if h.cyclic {
                    self.cyclic.extend(recv.iter().copied());
                }
                for (i, v) in args.iter().enumerate() {
                    self.apply_arg(&h, i, v, &recv);
                }
                Vec::new()
            }
            Expression::StaticMemberExpression(m) => {
                let recv = self.value(&m.object);
                self.method(c, &m.object, m.property.name.as_str(), recv, args)
            }
            Expression::PrivateFieldExpression(p) => {
                let recv = self.value(&p.object);
                self.method(c, &p.object, &format!("#{}", p.field.name), recv, args)
            }
            Expression::Identifier(id) => {
                let callee = self.inf.sym_of(id).map(|s| self.inf.a.aliased(s));
                let closures = callee.map(|s| self.of_sym(s)).unwrap_or_default();
                if !closures.is_empty() {
                    // A closure this walk built and read: calling it hands it
                    // the arguments, which its parameters may keep.
                    for v in &args {
                        self.leave(v);
                    }
                    return Vec::new();
                }
                let h = self.inf.callee_key(c).and_then(|k| self.holds.get(&k).cloned()).unwrap_or_else(Holds::unknown);
                let mut answer = Vec::new();
                for (i, v) in args.iter().enumerate() {
                    if h.keeps(i) {
                        self.leave(v);
                    }
                    if Holds::flag(&h.answers, i) {
                        answer.extend(v.iter().copied());
                    }
                }
                answer
            }
            other => {
                let f = self.value(other);
                self.leave(&f);
                for v in &args {
                    self.leave(v);
                }
                Vec::new()
            }
        }
    }

    fn this_class_base(&self) -> Option<String> {
        self.class.as_ref().and_then(|c| self.inf.a.classes.get(c)).and_then(|i| i.base.clone())
    }

    fn method(
        &mut self,
        c: &'a CallExpression<'a>,
        object: &'a Expression<'a>,
        name: &str,
        recv: Vec<Node>,
        args: Vec<Vec<Node>>,
    ) -> Vec<Node> {
        let recv_ty = self.inf.ty_at(object.node_id());
        match recv_ty.inner() {
            Ty::Array(_) | Ty::Map(..) | Ty::Set(_) => return self.container(c, name, recv, args),
            Ty::Str | Ty::Num | Ty::Bool => {
                for v in &args {
                    self.leave(v);
                }
                return Vec::new();
            }
            _ => {}
        }
        let key = self.inf.callee_key(c);
        let h = match key {
            Some(k) => self.holds.get(&k).cloned(),
            None => self.dispatched(object, name),
        }
        .unwrap_or_else(Holds::unknown);
        if h.keeps_this {
            self.leave(&recv);
        }
        if h.cyclic {
            self.cyclic.extend(recv.iter().copied());
        }
        let mut answer = Vec::new();
        for (i, v) in args.iter().enumerate() {
            self.apply_arg(&h, i, v, &recv);
            if Holds::flag(&h.answers, i) {
                answer.extend(v.iter().copied());
            }
        }
        if h.answers_this {
            answer.extend(recv.iter().copied());
        }
        answer
    }

    /// The join of every implementation a slot can reach, as the escape
    /// pass's `dispatched_summary` reads it.
    fn dispatched(&self, object: &Expression<'a>, name: &str) -> Option<Holds> {
        let Ty::Class(class) = self.inf.ty_at(object.node_id()).inner().clone() else { return None };
        self.inf.a.classes.get(&class)?;
        let impls = Infer::method_impls(&self.inf.a, &class, &VSlot::Method(name.to_string()));
        let mut joined: Option<Holds> = None;
        for key in &impls {
            let h = self.holds.get(key)?;
            match &mut joined {
                None => joined = Some(h.clone()),
                Some(j) => j.join(h),
            }
        }
        joined
    }

    /// A builtin container's method: what it stores goes into the receiver,
    /// and what it reads out was part of it.
    fn container(&mut self, c: &'a CallExpression<'a>, name: &str, recv: Vec<Node>, args: Vec<Vec<Node>>) -> Vec<Node> {
        const STORES: &[&str] = &["push", "unshift", "set", "add", "splice", "fill"];
        const READS: &[&str] = &["get", "at", "pop", "shift", "find", "findLast", "values", "keys", "entries"];
        const ASKS: &[&str] = &["has", "includes", "indexOf", "lastIndexOf", "delete", "clear", "join", "some", "every", "findIndex", "findLastIndex"];
        // Called with the elements and not kept, so what a callback does with
        // what it captured is all there is to it.
        const VISITS: &[&str] = &["forEach", "some", "every", "find", "findIndex", "findLast", "findLastIndex"];
        if STORES.contains(&name) {
            for v in &args {
                self.hold_all(v, &recv);
            }
            return Vec::new();
        }
        let answers_element = self.holds_refs(c.node_id());
        if READS.contains(&name) || ASKS.contains(&name) || VISITS.contains(&name) {
            for (i, v) in args.iter().enumerate() {
                let callback = c.arguments.get(i).and_then(|a| a.as_expression()).is_some_and(|x| {
                    matches!(x.without_parentheses(), Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_))
                });
                if !(callback && VISITS.contains(&name)) && !(name == "get" || name == "has" || name == "delete") {
                    self.leave(v);
                }
                if callback {
                    // The callback is handed the receiver's elements.
                    self.hold(&recv, Node::Out);
                    self.leave(v);
                }
            }
            return if answers_element && READS.contains(&name) { recv } else { Vec::new() };
        }
        self.leave(&recv);
        for v in &args {
            self.leave(v);
        }
        Vec::new()
    }

    /// Everything reachable, through what holds it, from what has left.
    fn gone(&self) -> HashSet<Node> {
        let mut holders: HashMap<Node, Vec<Node>> = HashMap::default();
        for &(held, holder) in &self.edges {
            holders.entry(holder).or_default().push(held);
        }
        let mut out: HashSet<Node> = HashSet::default();
        let mut work = vec![Node::Out];
        out.insert(Node::Out);
        while let Some(n) = work.pop() {
            for &held in holders.get(&n).map(Vec::as_slice).unwrap_or_default() {
                if out.insert(held) {
                    work.push(held);
                }
            }
        }
        out
    }

    /// What may outlive the frame though nothing outside holds it: objects
    /// that hold each other, with no frame object on the cycle to break it
    /// when the frame lets go, and everything such a cycle holds. `framed`
    /// are the values placed in the frame, which no cycle survives through.
    fn outliving(&self, framed: &HashSet<Node>) -> HashSet<Node> {
        let heap = |n: &Node| matches!(n, Node::Made(_)) && !framed.contains(n);
        // held -> holders, and holder -> held, over the heap values alone.
        let mut holders: HashMap<Node, Vec<Node>> = HashMap::default();
        let mut holds: HashMap<Node, Vec<Node>> = HashMap::default();
        for &(held, holder) in &self.edges {
            holds.entry(holder).or_default().push(held);
            if heap(&held) && heap(&holder) {
                holders.entry(held).or_default().push(holder);
            }
        }
        // A heap value is on a cycle when it reaches itself through the
        // values that hold it.
        let mut out: HashSet<Node> = HashSet::default();
        let nodes: HashSet<Node> = self.edges.iter().flat_map(|&(a, b)| [a, b]).filter(heap).collect();
        for &n in &nodes {
            let mut seen: HashSet<Node> = HashSet::default();
            let mut work: Vec<Node> = holders.get(&n).cloned().unwrap_or_default();
            while let Some(m) = work.pop() {
                if m == n {
                    out.insert(n);
                    break;
                }
                if seen.insert(m) {
                    work.extend(holders.get(&m).cloned().unwrap_or_default());
                }
            }
        }
        out.extend(self.cyclic.iter().copied());
        // And whatever those hold, which they keep alive with them.
        let mut work: Vec<Node> = out.iter().copied().collect();
        while let Some(n) = work.pop() {
            for &held in holds.get(&n).map(Vec::as_slice).unwrap_or_default() {
                if out.insert(held) {
                    work.push(held);
                }
            }
        }
        out
    }

    /// Whether `from` is held, directly or through what holds it, by `to`.
    fn reaches(&self, from: Node, to: Node) -> bool {
        let mut seen: HashSet<Node> = HashSet::default();
        let mut work = vec![from];
        while let Some(n) = work.pop() {
            if n == to {
                return true;
            }
            if !seen.insert(n) {
                continue;
            }
            for &(held, holder) in &self.edges {
                if held == n {
                    work.push(holder);
                }
            }
        }
        false
    }
}

/// Every name a subtree reads, and whether it reads `this`.
struct Names<'x, 'a> {
    inf: &'x Infer<'a>,
    out: Vec<SymbolId>,
    this: bool,
}

impl<'a> Visit<'a> for Names<'_, 'a> {
    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        if let Some(s) = self.inf.sym_of(it) {
            self.out.push(self.inf.a.aliased(s));
        }
    }
    fn visit_this_expression(&mut self, _: &ThisExpression) {
        self.this = true;
    }
    // A nested `function` has a `this` of its own.
    fn visit_function(&mut self, f: &Function<'a>, flags: oxc_syntax::scope::ScopeFlags) {
        let saved = self.this;
        oxc_ast_visit::walk::walk_function(self, f, flags);
        self.this = saved;
    }
}

impl<'a> Infer<'a> {
    /// What every body does with what it is handed, as this pass reads it.
    /// Optimistic to a fixpoint, the way the escape pass's own summaries are.
    pub(super) fn hold_summaries(&mut self, bodies: &[Callable<'a>], sums: &Summaries) -> HoldSums {
        let inits = self.class_inits();
        let mut holds: HoldSums = HoldSums::default();
        let mut seen: HashSet<&str> = HashSet::default();
        let ambiguous: HashSet<String> =
            bodies.iter().filter(|c| !seen.insert(c.key.as_str())).map(|c| c.key.clone()).collect();
        for c in bodies {
            holds.entry(c.key.clone()).or_default();
        }
        // A class with no constructor of its own still builds its fields and
        // runs its base's constructor with what it was handed.
        let implicit: Vec<String> = inits
            .keys()
            .filter(|class| !holds.contains_key(&ctor_key(class)))
            .cloned()
            .collect();
        for class in &implicit {
            holds.insert(ctor_key(class), Holds::default());
        }
        for k in &ambiguous {
            holds.insert(k.clone(), Holds::unknown());
        }
        for _ in 0..64 {
            let mut changed = false;
            for c in bodies {
                if ambiguous.contains(&c.key) {
                    continue;
                }
                self.file = c.file;
                let saved_scope = std::mem::replace(&mut self.scope, c.scope);
                let h = self.body_holds(c, &holds, sums);
                self.scope = saved_scope;
                let cur = holds.get_mut(&c.key).expect("a summary for every body");
                let mut next = cur.clone();
                next.join(&h);
                if next != *cur {
                    *cur = next;
                    changed = true;
                }
            }
            for class in &implicit {
                if let Some((f, _)) = inits.get(class) {
                    self.file = *f;
                }
                let h = self.implicit_ctor_holds(class, &inits, &holds, sums);
                let cur = holds.get_mut(&ctor_key(class)).expect("an implicit constructor's summary");
                let mut next = cur.clone();
                next.join(&h);
                if next != *cur {
                    *cur = next;
                    changed = true;
                }
            }
            if !changed {
                return holds;
            }
        }
        for h in holds.values_mut() {
            *h = Holds::unknown();
        }
        holds
    }

    fn body_holds(&self, c: &Callable<'a>, holds: &HoldSums, sums: &Summaries) -> Holds {
        let f = c.func;
        let Some(body) = &f.body else { return Holds::unknown() };
        if suspends(f) {
            return Holds::unknown();
        }
        let mut w = Walk::new(self, holds, sums);
        w.this = true;
        w.class = c.key.strip_prefix("ctor ").map(str::to_string).or_else(|| self.class_of_key(&c.key));
        let mut params: Vec<Option<SymbolId>> = Vec::new();
        // A parameter property is a store into the instance before the body
        // runs, `this.x = x` with no statement for the walk to read.
        let mut properties: Vec<usize> = Vec::new();
        for (i, p) in f.params.items.iter().enumerate() {
            let sym = match &p.pattern {
                BindingPattern::BindingIdentifier(id) => self.binding_sym(id),
                _ => None,
            };
            if sym.is_some() && super::decl::is_param_property(p) {
                properties.push(i);
            }
            if let Some(s) = sym {
                w.params.insert(s, i);
            }
            params.push(sym);
        }
        if f.params.rest.is_some() {
            return Holds::unknown();
        }
        // A constructor's class lays its fields out before the body runs,
        // and an initialiser is read as part of it.
        let inits = self.class_inits();
        let mine: Vec<&'a Expression<'a>> = match c.key.strip_prefix("ctor ") {
            Some(class) => {
                if self.ctor_keeps_this(class, sums) {
                    return Holds::unknown();
                }
                inits.get(class).map(|(_, v)| v.clone()).unwrap_or_default()
            }
            None => Vec::new(),
        };
        w.settle(|w| {
            for &i in &properties {
                w.hold(&[Node::Param(i)], Node::This);
            }
            for e in &mine {
                let v = w.value(e);
                w.hold(&v, Node::This);
            }
            w.stmts(&body.statements);
        });
        let gone = w.gone();
        let n = params.len();
        let mut h = Holds {
            keeps_this: gone.contains(&Node::This),
            keeps: vec![false; n],
            into_this: vec![false; n],
            holds_this: vec![false; n],
            answers_this: false,
            answers: vec![false; n],
            cyclic: false,
        };
        for (i, sym) in params.iter().enumerate() {
            let Some(s) = sym else {
                h.keeps[i] = true;
                continue;
            };
            let me = Node::Param(i);
            // A parameter held as a witness or read as a view keeps what it
            // was handed whatever the body does, as the escape pass says.
            let wrapped = self.a.var_ty.get(s).is_some_and(|t| match t.inner() {
                Ty::Iface(_) => true,
                Ty::Shape(k) => self.a.viewed.contains(k) || self.viewed.borrow().contains(k),
                _ => false,
            });
            h.keeps[i] = wrapped || gone.contains(&me);
            h.into_this[i] = w.reaches(me, Node::This);
            h.holds_this[i] = w.reaches(Node::This, me);
            h.answers[i] = w.answers.iter().any(|&a| a == me || w.reaches(me, a));
        }
        h.answers_this = w.answers.iter().any(|&a| a == Node::This || w.reaches(Node::This, a));
        h.cyclic = w.outliving(&HashSet::default()).contains(&Node::This);
        // Answering a parameter or something holding one is handing it to the
        // caller, who may keep it; that is the caller's to read through
        // `answers`, and anything else answered has left.
        for &a in &w.answers {
            if !matches!(a, Node::This | Node::Param(_)) && gone.contains(&a) {
                h.keeps_this |= w.reaches(Node::This, a);
            }
        }
        h
    }

    /// The class a method's key names, `@ts.Class.member`.
    fn class_of_key(&self, key: &str) -> Option<String> {
        let rest = key.strip_prefix("@ts.")?;
        let (class, _) = rest.split_once('.')?;
        self.a.classes.contains_key(class).then(|| class.to_string())
    }

    /// Every class this program declares at a module's top level, with the
    /// initialisers of its instance fields: what its constructor runs before
    /// its body, or all it runs where it has no body.
    fn class_inits(&self) -> HashMap<String, (FileId, Vec<&'a Expression<'a>>)> {
        let mut out: HashMap<String, (FileId, Vec<&'a Expression<'a>>)> = HashMap::default();
        for &f in &self.code {
            let program = self.graph.unit(f).program;
            for t in crate::loader::top_level(&program.body) {
                let Some((c, name)) = t.as_class() else { continue };
                if c.type_parameters.is_some() {
                    continue;
                }
                let Some(key) = self.class_key_in(name, f).cloned() else { continue };
                let mut exprs = Vec::new();
                for el in &c.body.body {
                    if let ClassElement::PropertyDefinition(p) = el
                        && !p.r#static
                        && let Some(v) = &p.value
                    {
                        exprs.push(v);
                    }
                }
                out.insert(key, (f, exprs));
            }
        }
        out
    }

    /// A constructor nobody wrote: the fields' initialisers, then the base's
    /// constructor with every argument handed straight on.
    fn implicit_ctor_holds(
        &self,
        class: &str,
        inits: &HashMap<String, (FileId, Vec<&'a Expression<'a>>)>,
        holds: &HoldSums,
        sums: &Summaries,
    ) -> Holds {
        let mut w = Walk::new(self, holds, sums);
        w.this = true;
        w.class = Some(class.to_string());
        for e in inits.get(class).map(|(_, v)| v.as_slice()).unwrap_or_default() {
            let v = w.value(e);
            w.hold(&v, Node::This);
        }
        let gone = w.gone();
        let mut h = Holds { keeps_this: gone.contains(&Node::This), ..Holds::default() };
        if let Some(base) = self.a.classes.get(class).and_then(|i| i.base.clone()) {
            match holds.get(&ctor_key(&base)) {
                Some(b) => {
                    let mut passed = b.clone();
                    passed.answers_this = false;
                    passed.answers.clear();
                    h.join(&passed);
                }
                None => return Holds::unknown(),
            }
        }
        h
    }

    /// The `new`s of one body whose group nothing outside holds, each with
    /// the group it dies with. Groups are numbered from `first` up.
    pub(super) fn frame_groups(
        &self,
        stmts: &[&'a Statement<'a>],
        holds: &HoldSums,
        sums: &Summaries,
        first: u32,
    ) -> Vec<(NodeId, u32)> {
        let mut w = Walk::new(self, holds, sums);
        w.settle(|w| {
            for s in stmts {
                w.stmt(s);
            }
        });
        // What this body answers is its caller's, so it has left.
        let answered = std::mem::take(&mut w.answers);
        w.leave(&answered);
        let gone = w.gone();
        let mut placed: Vec<(NodeId, u32)> = Vec::new();
        if w.roots.is_empty() {
            return placed;
        }
        // A group is the members connected by holding, either way round.
        let mut parent: HashMap<Node, Node> = HashMap::default();
        fn find(parent: &mut HashMap<Node, Node>, n: Node) -> Node {
            let p = *parent.get(&n).unwrap_or(&n);
            if p == n {
                return n;
            }
            let r = find(parent, p);
            parent.insert(n, r);
            r
        }
        for &(a, b) in &w.edges {
            if gone.contains(&a) || gone.contains(&b) {
                continue;
            }
            let (ra, rb) = (find(&mut parent, a), find(&mut parent, b));
            if ra != rb {
                parent.insert(ra, rb);
            }
        }
        // The roots that could go in the frame. A member lives to the body's
        // exit, so one made inside a loop would be made again into the same
        // frame slot while the last one's fields were still held, and one a
        // local outside its loop names outlives its iteration too.
        let mut framed: HashSet<Node> = w
            .roots
            .iter()
            .filter(|&&(new, sym)| {
                !gone.contains(&Node::Made(new))
                    && !w.outlives_loop.contains(&new)
                    && w.declared_in.get(&sym).copied().flatten().is_none()
            })
            .map(|&(new, _)| Node::Made(new))
            .collect();
        // Less any a surviving cycle would point into once the frame is
        // gone, until that settles: a root taken back is a heap value that
        // may close a cycle itself.
        loop {
            let outliving = w.outliving(&framed);
            let before = framed.len();
            framed.retain(|n| !outliving.contains(n));
            if framed.len() == before {
                break;
            }
        }
        let mut ids: HashMap<Node, u32> = HashMap::default();
        for &(new, _) in &w.roots {
            let node = Node::Made(new);
            if !framed.contains(&node) {
                continue;
            }
            let root = find(&mut parent, node);
            let next = first + ids.len() as u32;
            let id = *ids.entry(root).or_insert(next);
            placed.push((new, id));
        }
        placed
    }
}
