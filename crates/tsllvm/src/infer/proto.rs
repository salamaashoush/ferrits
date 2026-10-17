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
    pub(super) fn prototype_objects(&mut self) {
        // Every place an object is made out of a prototype, and the class
        // each prototype's slots are held in.
        let mut sites: Vec<Site> = Vec::new();
        let mut protos: Vec<(SymbolId, String, FileId, NodeId, NodeId)> = Vec::new();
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
                let proto = match protos.iter().find(|(s, ..)| *s == sym) {
                    Some((_, class, ..)) => class.clone(),
                    None => {
                        let class = self.unique(&format!("{}.prototype", p.name));
                        self.a.proto_objects.insert(declarator, class.clone());
                        protos.push((sym, class.clone(), file, binding, init));
                        class
                    }
                };
                let (made, own) = self.created_writes(at);
                sites.push(Site { call: c.node_id(), made, proto, own });
            }
        }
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
            let mut info = blank_class(class.clone());
            for (name, ty) in slots {
                let ty = match ty {
                    Ty::Fn(sig) => Ty::Fn(Box::new(method_receiver(*sig))),
                    ty => ty,
                };
                info.proto.push(Field { optional: false, name, ty, repr: Repr::F64 });
            }
            self.a.class_order.push(class.clone());
            self.a.classes.insert(class, info);
        }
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
