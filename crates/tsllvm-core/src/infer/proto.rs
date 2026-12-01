//! Objects a program makes out of a prototype object, laid out as classes
//! while compiling.
//!
//! `Object.create(P)` with `P` a module's `const` is how Effect and code like
//! it write a class without `class`: `P` holds the methods, and the object the
//! call answers holds what the program writes onto it next. Here `P` becomes
//! a class of its own. Each property of `P` is a prototype slot of that class,
//! held once and stored where `P` is declared, the same slot
//! `Object.assign(C.prototype, P)` fills; each property the program writes
//! onto a created object is a field. The call allocates an instance and the
//! reads, the calls through a slot and the conversions to an interface are a
//! class's, which is where a prototype's lookup costs nothing at run time.
//!
//! The fields are the names written through the binding the call
//! initialises, `const o = Object.create(P)`, which is what a factory looks
//! like. A name some object made out of `P` may not have, written under a
//! condition or at only some of the places `P` is created, is absent until
//! written, which is what it is in node.

use std::sync::Arc;
use super::*;
use super::decl::{blank_class, method_receiver};
use oxc_ast::AstKind;

/// `Object.create(p)` with the global `Object` and an identifier argument.
fn create_argument<'a>(c: &'a CallExpression<'a>) -> Option<&'a IdentifierReference<'a>> {
    let Expression::StaticMemberExpression(m) = c.callee.without_parentheses() else { return None };
    let Expression::Identifier(object) = &m.object else { return None };
    if object.name != "Object" || m.property.name != "create" || c.arguments.len() != 1 {
        return None;
    }
    match c.arguments[0].as_expression()?.without_parentheses() {
        Expression::Identifier(p) => Some(p),
        _ => None,
    }
}

impl<'a> Infer<'a> {
    /// Before any class is defined: every function whose `prototype` the
    /// program sets, as a class of its own, and every `const` whose value is
    /// one of those, so that `class X extends Base` finds its base.
    pub(super) fn prototype_classes(&mut self, files: &[FileId]) {
        for &f in files {
            self.file = f;
            let sem = self.sem();
            for node in sem.nodes().iter() {
                let AstKind::AssignmentExpression(a) = node.kind() else { continue };
                let Some(ctor) = self.prototype_write(a) else { continue };
                let Some((file, declarator, binding, init)) = self.module_const(ctor.proto) else { continue };
                let proto = self.proto_class(ctor.proto, file, declarator, binding, init);
                let class = self.unique(&ctor.name);
                self.a.proto_parents.insert(class.clone(), proto);
                self.a.class_order.push(class.clone());
                self.forget_members(&class);
                self.a.classes.insert(class.clone(), blank_class(class.clone()));
                self.a.proto_ctors.insert(ctor.sym, (class.clone(), ctor.runs));
                self.a.ctor_this.insert(ctor.function, class.clone());
                self.a.prototype_writes.insert(ctor.write);
                if let Some(init) = ctor.init {
                    self.a.ctor_inits.insert(init);
                }
                self.proto_plan.ctors.push((f, ctor.function, class));
            }
            for node in sem.nodes().iter() {
                let AstKind::VariableDeclarator(d) = node.kind() else { continue };
                let (BindingPattern::BindingIdentifier(id), Some(init)) = (&d.id, &d.init) else { continue };
                let Expression::CallExpression(call) = crate::infer::cast_inner(init) else { continue };
                let Some(class) = self.class_iife(call) else { continue };
                let Some(local) = id.symbol_id.get() else { continue };
                let sym = self.global_sym(local);
                self.a.ctor_values.insert(sym, class.clone());
                self.a.class_inits.insert(call.node_id(), class);
            }
        }
    }

    /// `(function () { function F() {} F.prototype = P; return F })()`, or
    /// the same with an arrow or a `const F = function`: a call that defines
    /// one constructor function, sets its prototype and answers it, which is
    /// its class and nothing else.
    fn class_iife(&self, call: &'a CallExpression<'a>) -> Option<String> {
        if !call.arguments.is_empty() {
            return None;
        }
        let statements = match call.callee.without_parentheses() {
            Expression::FunctionExpression(f) if f.params.items.is_empty() && !f.r#async && !f.generator => &f.body.as_ref()?.statements,
            Expression::ArrowFunctionExpression(f) if f.params.items.is_empty() && !f.r#async => match &f.body {
                ArrowFunctionBody::FunctionBody(b) => &b.statements,
                _ => return None,
            },
            _ => return None,
        };
        let (Statement::ReturnStatement(r), rest) = statements.split_last()? else { return None };
        let Expression::Identifier(answered) = crate::infer::cast_inner(r.argument.as_ref()?) else { return None };
        let sym = self.sym_of(answered)?;
        let (class, _) = self.a.proto_ctors.get(&sym)?;
        let only_it = rest.iter().all(|st| match st {
            Statement::FunctionDeclaration(f) => f.id.as_ref().is_some_and(|id| id.name == answered.name),
            Statement::VariableDeclaration(v) => v.declarations.iter().all(|d| {
                matches!(&d.id, BindingPattern::BindingIdentifier(id) if id.name == answered.name)
            }),
            Statement::ExpressionStatement(e) => self.a.prototype_writes.contains(&e.expression.without_parentheses().node_id()),
            _ => false,
        });
        only_it.then(|| class.clone())
    }

    pub(super) fn prototype_objects(&mut self) {
        // Every place an object is made out of a prototype, and the class
        // each prototype's slots are held in.
        let mut sites: Vec<Site> = Vec::new();
        for f in self.code.clone() {
            self.file = f;
            let sem = self.sem();
            let nodes = sem.nodes();
            for (at, node) in nodes.iter_enumerated() {
                let AstKind::CallExpression(c) = node.kind() else { continue };
                let Some(p) = create_argument(c) else { continue };
                let Expression::StaticMemberExpression(m) = c.callee.without_parentheses() else { continue };
                let Expression::Identifier(object) = &m.object else { continue };
                if self.sym_of(object).is_some() {
                    continue;
                }
                let Some(sym) = self.sym_of(p) else { continue };
                let Some((file, declarator, binding, init)) = self.module_const(sym) else { continue };
                let proto = self.proto_class(sym, file, declarator, binding, init);
                let (made, own) = self.created_writes(at);
                sites.push(Site { call: c.node_id(), made, proto, own });
            }
        }
        // A function whose `prototype` the program sets is a class: `new F`
        // makes an object of it and runs `F` with the object as `this`, and
        // its fields are what `F` writes there.
        for (file, function, class) in std::mem::take(&mut self.proto_plan.ctors) {
            self.file = file;
            let mut absent = false;
            let mut fields = Vec::new();
            for w in self.constructor_writes(function) {
                absent |= !w.always;
                let ty = if w.always { w.ty } else { w.ty.opt() };
                fields.push(Field { optional: !w.always, name: w.name, ty, repr: Repr::F64 });
            }
            if absent {
                self.a.observed_class_properties.insert(class.clone());
            }
            self.a.classes.get_mut(&class).expect("registered").fields = fields;
        }
        let protos = std::mem::take(&mut self.proto_plan.protos);
        // One class per prototype and set of own properties, which is what
        // an engine's hidden class is: the objects one factory makes share
        // a layout, and the slots are the prototype's.
        let mut layouts: Vec<(String, Vec<Field>, String)> = Vec::new();
        let mut made: HashMap<NodeId, String> = HashMap::default();
        for site in sites {
            // An object that is itself a prototype holds what it was given
            // and nothing writes it again, so its properties keep their
            // literals the way a `readonly` field does: a `_tag` there is
            // the discriminant every object made out of it reads.
            let prototype = protos.iter().any(|(.., init)| *init == site.made);
            let mut fields: Vec<Field> = Vec::new();
            let mut absent = false;
            for w in site.own {
                absent |= !w.always;
                let ty = match w.lit {
                    Some(lit) if prototype => lit,
                    _ => w.ty,
                };
                let ty = if w.always { ty } else { ty.opt() };
                fields.push(Field { optional: !w.always, name: w.name, ty, repr: Repr::F64 });
            }
            let same = |f: &[Field]| f.len() == fields.len()
                && f.iter().zip(&fields).all(|(a, b)| a.name == b.name && a.ty == b.ty && a.optional == b.optional);
            let class = match layouts.iter().find(|(p, f, _)| *p == site.proto && same(f)) {
                Some((.., class)) => class.clone(),
                None => {
                    let class = self.unique(&format!("{}.object", site.proto.trim_end_matches(".prototype")));
                    self.forget_members(&class);
                    let mut info = blank_class(class.clone());
                    info.fields = fields.clone();
                    // Which of them an object has is the object's to say, and
                    // it is read wherever the object is enumerated.
                    if absent {
                        self.a.observed_class_properties.insert(class.clone());
                    }
                    self.a.proto_parents.insert(class.clone(), site.proto.clone());
                    self.a.class_order.push(class.clone());
                    self.a.classes.insert(class.clone(), info);
                    layouts.push((site.proto.clone(), fields, class.clone()));
                    class
                }
            };
            made.insert(site.made, class.clone());
            self.a.created.insert(site.call, class);
        }
        // The slots: the properties the prototype holds. One made out of
        // another prototype holds its own properties and reads the rest
        // through that one's; a literal holds what its declared type says. A
        // function there is called off an instance, which is its `this`
        // however the type spelled it: `Omit` makes a method a property.
        for (_, class, file, binding, init) in protos {
            self.file = file;
            let slots: Vec<(String, Ty)> = match made.get(&init) {
                Some(instance) => {
                    self.a.proto_parents.insert(class.clone(), self.a.proto_parents[instance].clone());
                    self.a.classes[instance].fields.iter().map(|f| (f.name.clone(), f.ty.clone())).collect()
                }
                None => self.checked_properties(binding, Span::default()),
            };
            let info = self.a.classes.get_mut(&class).expect("registered");
            for (name, ty) in slots {
                let ty = match ty {
                    Ty::Fn(sig) => Ty::Fn(Arc::new(method_receiver(Arc::unwrap_or_clone(sig)))),
                    ty => ty,
                };
                info.proto.push(Field { optional: false, name, ty, repr: Repr::F64 });
            }
        }
    }

    /// The class a prototype's slots are held in, made the first time the
    /// prototype is met.
    fn proto_class(
        &mut self,
        sym: SymbolId,
        file: FileId,
        declarator: NodeId,
        binding: NodeId,
        init: NodeId,
    ) -> String {
        if let Some((_, class, ..)) = self.proto_plan.protos.iter().find(|(s, ..)| *s == sym) {
            return class.clone();
        }
        let class = self.unique(&format!("{}.prototype", self.graph.symbol_name(sym)));
        self.a.proto_objects.insert(declarator, class.clone());
        // Registered now so a class may name it before its slots are read.
        self.a.class_order.push(class.clone());
        self.forget_members(&class);
        self.a.classes.insert(class.clone(), blank_class(class.clone()));
        self.proto_plan.protos.push((sym, class.clone(), file, binding, init));
        class
    }

    /// `F.prototype = P` with `F` a function this file binds and `P` a name:
    /// a function expression a `const` holds, however it is cast, or a
    /// declared function with nothing in its body.
    fn prototype_write(&self, a: &'a AssignmentExpression<'a>) -> Option<Ctor> {
        if a.operator != AssignmentOperator::Assign {
            return None;
        }
        let AssignmentTarget::StaticMemberExpression(m) = &a.left else { return None };
        let Expression::Identifier(f) = &m.object else { return None };
        let Expression::Identifier(p) = a.right.without_parentheses() else { return None };
        if m.property.name != "prototype" {
            return None;
        }
        let sem = self.sem();
        let local = sem.scoping().get_reference(f.reference_id.get()?).symbol_id()?;
        let declared = sem.scoping().symbol_declaration(local);
        let (function, init) = match sem.nodes().kind(declared) {
            AstKind::VariableDeclarator(d) => {
                let AstKind::VariableDeclaration(v) = sem.nodes().parent_kind(declared) else { return None };
                if v.kind != VariableDeclarationKind::Const {
                    return None;
                }
                let init = d.init.as_ref()?;
                let mut e = init.without_parentheses();
                loop {
                    e = match e {
                        Expression::TSAsExpression(x) => x.expression.without_parentheses(),
                        Expression::TSSatisfiesExpression(x) => x.expression.without_parentheses(),
                        Expression::TSNonNullExpression(x) => x.expression.without_parentheses(),
                        _ => break,
                    };
                }
                let Expression::FunctionExpression(function) = e else { return None };
                let outer = init.without_parentheses().node_id();
                (&**function, (outer != function.node_id()).then_some(outer))
            }
            AstKind::Function(function) if function.body.as_ref().is_some_and(|b| b.statements.is_empty()) => (function, None),
            _ => return None,
        };
        if function.r#async || function.generator {
            return None;
        }
        Some(Ctor {
            runs: function.body.as_ref().is_some_and(|b| !b.statements.is_empty()),
            sym: self.sym_of(f)?,
            name: f.name.to_string(),
            function: function.node_id(),
            init,
            write: a.node_id(),
            proto: self.sym_of(p)?,
        })
    }

    /// What a constructor function writes onto `this` in its own body, each
    /// name once and in the order written, `always` where the write is a
    /// statement of the body itself.
    fn constructor_writes(&mut self, function: NodeId) -> Vec<Write> {
        let sem = self.sem();
        let nodes = sem.nodes();
        let Some(local) = self.graph.unit(self.file).local_node_id(function) else { return Vec::new() };
        let mut out: Vec<Write> = Vec::new();
        for (at, node) in nodes.iter_enumerated() {
            let AstKind::AssignmentExpression(a) = node.kind() else { continue };
            if a.operator != AssignmentOperator::Assign {
                continue;
            }
            let AssignmentTarget::StaticMemberExpression(m) = &a.left else { continue };
            if !matches!(m.object, Expression::ThisExpression(_)) {
                continue;
            }
            let owner = nodes.ancestor_ids(at).find(|&n| matches!(nodes.kind(n), AstKind::Function(_)));
            if owner != Some(local) {
                continue;
            }
            let statement = nodes.parent_id(at);
            let always = matches!(nodes.kind(statement), AstKind::ExpressionStatement(_))
                && matches!(nodes.parent_kind(statement), AstKind::FunctionBody(_))
                && nodes.parent_id(nodes.parent_id(statement)) == local;
            let Some(ty) = self.checked_lowered(a.right.node_id(), a.right.span()) else { continue };
            let name = m.property.name.to_string();
            match out.iter_mut().find(|w| w.name == name) {
                Some(w) => w.always |= always,
                None => out.push(Write { name, ty, lit: None, span: a.right.span(), always }),
            }
        }
        out
    }

    /// The `const` at a module's top level a program-wide symbol is, as the
    /// file declaring it, the declarator's node, its binding's and its
    /// initialiser's.
    fn module_const(&self, sym: SymbolId) -> Option<(FileId, NodeId, NodeId, NodeId)> {
        let i = sym.index();
        let (file, unit) = self.graph.units.iter().enumerate().rev().find(|(_, u)| i >= u.sym_base)?;
        let local = SymbolId::from_usize(i - unit.sym_base);
        let scoping = unit.semantic.scoping();
        if local.index() >= scoping.symbols_len() || scoping.symbol_scope_id(local) != scoping.root_scope_id() {
            return None;
        }
        let nodes = unit.semantic.nodes();
        let declared = scoping.symbol_declaration(local);
        let AstKind::VariableDeclarator(d) = nodes.kind(declared) else { return None };
        let AstKind::VariableDeclaration(v) = nodes.parent_kind(declared) else { return None };
        let BindingPattern::BindingIdentifier(id) = &d.id else { return None };
        let init = d.init.as_ref()?.without_parentheses();
        let init = match init {
            Expression::TSAsExpression(e) => e.expression.without_parentheses(),
            Expression::TSSatisfiesExpression(e) => e.expression.without_parentheses(),
            e => e,
        };
        (v.kind == VariableDeclarationKind::Const).then(|| (file as FileId, d.node_id(), id.node_id(), init.node_id()))
    }

    /// What a program puts on the object `Object.create` made at `at`, and
    /// the node of the expression whose value the object then is. That is
    /// the call, or the `Object.assign(Object.create(P), ...)` around it
    /// whose sources are its first properties; after either, `const o =`
    /// and then `o.name = value` anywhere the binding reaches, in the order
    /// written. A write is `always` where it is a statement of the list
    /// declaring `o`, which makes it a property every object made here has.
    fn created_writes(&mut self, at: oxc_syntax::node::NodeId) -> (NodeId, Vec<Write>) {
        let sem = self.sem();
        let nodes = sem.nodes();
        let scoping = sem.scoping();
        let mut out: Vec<Write> = Vec::new();
        let AstKind::CallExpression(create) = nodes.kind(at) else { unreachable!("a call") };
        let mut made = (at, create.node_id());
        let parent = nodes.parent_id(at);
        if let AstKind::CallExpression(assign) = nodes.kind(parent)
            && is_object_assign(assign)
            && assign.arguments.first().and_then(|a| a.as_expression()).is_some_and(|e| e.without_parentheses().node_id() == create.node_id())
        {
            made = (parent, assign.node_id());
            for source in assign.arguments.iter().skip(1) {
                let Some(e) = source.as_expression() else { continue };
                // The literal a property is written as, which the source's
                // type has already widened: `Object.assign` infers its
                // parameter from a mutable position.
                let mut literal: Vec<(String, Ty)> = Vec::new();
                if let Expression::ObjectExpression(o) = e.without_parentheses() {
                    for p in &o.properties {
                        let ObjectPropertyKind::ObjectProperty(p) = p else { continue };
                        let (Some(name), false) = (p.key.static_name(), p.method) else { continue };
                        if let Some(t) = self.checked_literal(p.value.node_id(), p.value.span()) {
                            literal.push((name.to_string(), t));
                        }
                    }
                }
                for (name, ty) in self.checked_properties(e.node_id(), e.span()) {
                    let lit = literal.iter().find(|(n, _)| *n == name).map(|(_, t)| t.clone());
                    out.push(Write { name, ty, lit, span: e.span(), always: true });
                }
            }
        }
        let mut written: Vec<Write> = Vec::new();
        let declarator = nodes.parent_id(made.0);
        if let AstKind::VariableDeclarator(d) = nodes.kind(declarator)
            && let BindingPattern::BindingIdentifier(id) = &d.id
            && let Some(local) = id.symbol_id.get()
        {
            let list = nodes.parent_id(nodes.parent_id(declarator));
            for &r in scoping.get_resolved_reference_ids(local) {
                let reference = scoping.get_reference(r).node_id();
                let Some(assign) = nodes.ancestor_ids(reference).take(3).find(|&n| matches!(nodes.kind(n), AstKind::AssignmentExpression(_))) else {
                    continue;
                };
                let AstKind::AssignmentExpression(a) = nodes.kind(assign) else { continue };
                if a.operator != AssignmentOperator::Assign {
                    continue;
                }
                let AssignmentTarget::StaticMemberExpression(m) = &a.left else { continue };
                let Expression::Identifier(o) = &m.object else { continue };
                if o.reference_id.get() != Some(r) {
                    continue;
                }
                let statement = nodes.parent_id(assign);
                let always = matches!(nodes.kind(statement), AstKind::ExpressionStatement(_)) && nodes.parent_id(statement) == list;
                let Some(ty) = self.checked_lowered(a.right.node_id(), a.right.span()) else { continue };
                let lit = self.checked_literal(a.right.node_id(), a.right.span());
                written.push(Write { name: m.property.name.to_string(), ty, lit, span: a.right.span(), always });
            }
        }
        written.sort_by_key(|w| w.span.start);
        out.extend(written);
        // Each name once, at its first write, there wherever any write of it
        // always runs.
        let mut once: Vec<Write> = Vec::new();
        for w in out {
            match once.iter_mut().find(|o| o.name == w.name) {
                Some(o) => {
                    o.always |= w.always;
                    if o.ty != w.ty {
                        o.ty = self.join_types(vec![o.ty.clone(), w.ty]).unwrap_or(Ty::Unknown);
                    }
                    if o.lit != w.lit {
                        o.lit = None;
                    }
                }
                None => once.push(w),
            }
        }
        (made.1, once)
    }
}

/// `Object.assign(...)` with the global `Object`.
fn is_object_assign(c: &CallExpression<'_>) -> bool {
    let Expression::StaticMemberExpression(m) = c.callee.without_parentheses() else { return false };
    matches!(&m.object, Expression::Identifier(o) if o.name == "Object") && m.property.name == "assign"
}

/// What the first pass found for the second to lay out.
#[derive(Default)]
pub(super) struct Plan {
    /// Prototype objects: the binding, the class of its slots, and where it
    /// is declared.
    protos: Vec<(SymbolId, String, FileId, NodeId, NodeId)>,
    /// Constructor functions: the file, the function's node and its class.
    ctors: Vec<(FileId, NodeId, String)>,
}

/// A function whose `prototype` is set to a prototype object.
struct Ctor {
    runs: bool,
    sym: SymbolId,
    name: String,
    function: NodeId,
    /// The initialiser around the function where it is cast.
    init: Option<NodeId>,
    write: NodeId,
    proto: SymbolId,
}

/// One place an object is made out of a prototype.
struct Site {
    call: NodeId,
    /// The expression whose value the object is.
    made: NodeId,
    proto: String,
    own: Vec<Write>,
}

/// One property a program writes onto a created object.
struct Write {
    name: String,
    ty: Ty,
    /// The literal the value is, where it is one.
    lit: Option<Ty>,
    span: Span,
    always: bool,
}
