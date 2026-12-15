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
use super::decl::{blank_class, discover_js_fields_in_bodies, field_name, method_receiver};
use oxc_ast::AstKind;

/// Whether `left` is a CommonJS export write (`module.exports = ...`,
/// `module.exports.<prop> = ...`, or `exports.<prop> = ...`) where `module` /
/// `exports` is not lexically shadowed.
pub fn cjs_export_target(
    left: &AssignmentTarget<'_>,
    is_bound: impl Fn(&IdentifierReference<'_>) -> bool,
) -> bool {
    let AssignmentTarget::StaticMemberExpression(m) = left else { return false };
    match m.object.without_parentheses() {
        Expression::Identifier(id) => {
            if is_bound(id) {
                return false;
            }
            (id.name == "module" && m.property.name == "exports") || id.name == "exports"
        }
        Expression::StaticMemberExpression(inner) => {
            matches!(inner.object.without_parentheses(), Expression::Identifier(id) if id.name == "module" && !is_bound(id))
                && inner.property.name == "exports"
        }
        _ => false,
    }
}

/// Walk module-level statements including `if (...) { ... }` blocks for
/// top-level assignments (the UMD/CJS guard pattern).
fn walk_top_stmts<'a>(stmts: &'a [Statement<'a>], f: &mut impl FnMut(&'a Statement<'a>)) {
    for stmt in stmts {
        f(stmt);
        match stmt {
            Statement::BlockStatement(b) => walk_top_stmts(&b.body, f),
            Statement::IfStatement(i) => {
                walk_top_stmt(&i.consequent, f);
                if let Some(alt) = &i.alternate {
                    walk_top_stmt(alt, f);
                }
            }
            _ => {}
        }
    }
}

fn walk_top_stmt<'a>(stmt: &'a Statement<'a>, f: &mut impl FnMut(&'a Statement<'a>)) {
    f(stmt);
    match stmt {
        Statement::BlockStatement(b) => walk_top_stmts(&b.body, f),
        Statement::IfStatement(i) => {
            walk_top_stmt(&i.consequent, f);
            if let Some(alt) = &i.alternate {
                walk_top_stmt(alt, f);
            }
        }
        _ => {}
    }
}

fn is_object_create_null(expr: &Expression<'_>) -> bool {
    let Expression::CallExpression(c) = expr.without_parentheses() else { return false };
    let Expression::StaticMemberExpression(m) = c.callee.without_parentheses() else { return false };
    let Expression::Identifier(o) = m.object.without_parentheses() else { return false };
    o.name == "Object"
        && m.property.name == "create"
        && c.arguments.len() == 1
        && matches!(c.arguments[0].as_expression().map(Expression::without_parentheses), Some(Expression::NullLiteral(_)))
}

/// `Object.create(p)` or `Object.create(p, descriptors)` with the global
/// `Object`, an identifier prototype argument, and an optional object literal
/// of property descriptors (or `undefined`).
fn create_argument<'a>(
    c: &'a CallExpression<'a>,
) -> Option<(&'a IdentifierReference<'a>, Option<&'a ObjectExpression<'a>>)> {
    let Expression::StaticMemberExpression(m) = c.callee.without_parentheses() else { return None };
    let Expression::Identifier(object) = &m.object else { return None };
    if object.name != "Object" || m.property.name != "create" || !(1..=2).contains(&c.arguments.len()) {
        return None;
    }
    let descriptors = match c.arguments.get(1) {
        None => None,
        Some(arg) => match arg.as_expression()?.without_parentheses() {
            Expression::Identifier(id) if id.name == "undefined" => None,
            Expression::UnaryExpression(u) if u.operator == UnaryOperator::Void => None,
            Expression::ObjectExpression(o)
                if o.properties.iter().all(|p| {
                    matches!(
                        p,
                        ObjectPropertyKind::ObjectProperty(pr)
                            if matches!(pr.value.without_parentheses(), Expression::ObjectExpression(_))
                    )
                }) =>
            {
                Some(&**o)
            }
            _ => return None,
        },
    };
    match c.arguments[0].as_expression()?.without_parentheses() {
        Expression::Identifier(p) => Some((p, descriptors)),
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
                self.proto_plan.ctors.push((f, ctor.function, ctor.init, class));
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
                if is_object_assign(c) && c.arguments.len() >= 2 {
                    if let Some(first) = c.arguments[0].as_expression()
                        && let Expression::StaticMemberExpression(m) = first.without_parentheses()
                        && m.property.name == "prototype"
                        && let Expression::Identifier(target_id) = m.object.without_parentheses()
                        && let Some(ref_id) = target_id.reference_id.get()
                        && let Some(target_local) = sem.scoping().get_reference(ref_id).symbol_id()
                        && let AstKind::Class(class_decl) = nodes.kind(sem.scoping().symbol_declaration(target_local))
                    {
                        for arg in &c.arguments[1..] {
                            let Some(Expression::Identifier(src_id)) = arg.as_expression().map(Expression::without_parentheses) else {
                                continue;
                            };
                            let Some(sref) = src_id.reference_id.get() else { continue };
                            let Some(slocal) = sem.scoping().get_reference(sref).symbol_id() else { continue };
                            let AstKind::VariableDeclarator(d) = nodes.kind(sem.scoping().symbol_declaration(slocal)) else {
                                continue;
                            };
                            let Some(init) = d.init.as_ref() else { continue };
                            let proto_init = crate::infer::cast_inner(init);
                            if let Some((psym, pfile, pdecl, pbinding, pinit)) = self.helper_proto_parent(proto_init.node_id()) {
                                let parent_class = self.proto_class(psym, pfile, pdecl, pbinding, pinit);
                                self.local_proto_parents.insert(class_decl.node_id(), parent_class.clone());
                                if let Some(cname) = self.class_value(&m.object) {
                                    self.a.proto_parents.insert(cname, parent_class);
                                }
                            }
                        }
                    }
                    continue;
                }
                let Some((p, descriptors)) = create_argument(c) else { continue };
                let Expression::StaticMemberExpression(m) = c.callee.without_parentheses() else { continue };
                let Expression::Identifier(object) = &m.object else { continue };
                if self.sym_of(object).is_some() {
                    continue;
                }
                let Some(sym) = self.sym_of(p) else { continue };
                let Some((file, declarator, binding, init)) = self.module_const(sym) else { continue };
                let proto = self.proto_class(sym, file, declarator, binding, init);
                let cw = self.created_writes(at, descriptors);
                sites.push(Site {
                    file: f,
                    call: c.node_id(),
                    made: cw.made,
                    declarator: cw.declarator,
                    explicit_target: cw.explicit_target,
                    proto,
                    own: cw.own,
                    accessors: cw.accessors,
                });
            }
        }
        // A function whose `prototype` the program sets is a class: `new F`
        // makes an object of it and runs `F` with the object as `this`, and
        // its fields are what `F` writes there.
        for (file, function, init, class) in std::mem::take(&mut self.proto_plan.ctors) {
            self.file = file;
            // When the constructor carries a construct-signature cast (e.g.
            // `as unknown as { new<A, E>(): Deferred<A, E>; prototype: any }`),
            // read its declared instance type so `this.resumes = undefined`
            // keeps the interface's exact field type (`Array<Fn> | undefined`)
            // rather than widening to `unknown` (which would copy arrays on
            // every view read and lose in-place `.push(...)` mutations).
            let declared_ret: Option<Ty> = init.and_then(|init_node| {
                let local = self.graph.unit(file).local_node_id(init_node)?;
                let span = self.sem().nodes().kind(local).span();
                let ty = self.checked_lowered(init_node, span)?;
                match ty.inner() {
                    Ty::Fn(sig) if sig.construct => Some(sig.ret.clone()),
                    _ => None,
                }
            });
            let mut absent = false;
            let mut fields = Vec::new();
            for w in self.constructor_writes(function) {
                absent |= !w.always;
                let base = if matches!(w.ty, Ty::Undef | Ty::Null | Ty::Never) {
                    declared_ret
                        .as_ref()
                        .and_then(|ret| self.a.data_member(ret, &w.name))
                        .unwrap_or(Ty::Unknown)
                } else {
                    w.ty
                };
                let ty = if w.always { base } else { base.opt() };
                fields.push(Field { optional: !w.always, name: w.name, ty, repr: Repr::F64 });
            }
            if absent {
                self.a.observed_class_properties.insert(class.clone());
            }
            self.a.classes.get_mut(&class).expect("registered").fields = fields;
        }
        let mut protos = std::mem::take(&mut self.proto_plan.protos);
        // One class per prototype and set of own properties, which is what
        // an engine's hidden class is: the objects one factory makes share
        // a layout, and the slots are the prototype's.
        struct CreatedSite {
            file: FileId,
            declarator: NodeId,
            explicit_target: Option<u32>,
            class: String,
            proto: String,
        }
        let mut layouts: Vec<(String, Vec<Field>, Option<u32>, String)> = Vec::new();
        let mut made: HashMap<NodeId, String> = HashMap::default();
        let mut site_accessors: HashMap<String, Vec<ProtoAccessor>> = HashMap::default();
        let mut created_sites: Vec<CreatedSite> = Vec::new();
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
                    _ if !prototype && matches!(w.ty, Ty::Undef | Ty::Null | Ty::Never) => Ty::Unknown,
                    _ => w.ty,
                };
                let ty = if w.always { ty } else { ty.opt() };
                fields.push(Field { optional: !w.always, name: w.name, ty, repr: Repr::F64 });
            }
            let same = |f: &[Field]| f.len() == fields.len()
                && f.iter().zip(&fields).all(|(a, b)| a.name == b.name && a.ty == b.ty && a.optional == b.optional);
            let class = match layouts
                .iter()
                .find(|(p, f, tgt, _)| site.accessors.is_empty() && *p == site.proto && *tgt == site.explicit_target && same(f))
            {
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
                    if site.accessors.is_empty() {
                        layouts.push((site.proto.clone(), fields, site.explicit_target, class.clone()));
                    }
                    class
                }
            };
            if !prototype {
                created_sites.push(CreatedSite {
                    file: site.file,
                    declarator: site.declarator,
                    explicit_target: site.explicit_target,
                    class: class.clone(),
                    proto: site.proto.clone(),
                });
            }
            if !site.accessors.is_empty() {
                if prototype {
                    site_accessors.insert(class.clone(), site.accessors);
                } else {
                    for acc in site.accessors {
                        self.install_proto_accessor(&class, &acc);
                        self.proto_plan.accessors.push((class.clone(), acc));
                    }
                }
            }
            made.insert(site.made, class.clone());
            self.a.created.insert(site.call, class);
        }
        // The slots: the properties the prototype holds. One made out of
        // another prototype holds its own properties and reads the rest
        // through that one's; a literal holds what its declared type says. A
        // function there is called off an instance, which is its `this`
        // however the type spelled it: `Omit` makes a method a property.
        let mut idx = 0;
        while idx < protos.len() {
            let (_, class, file, binding, init) = protos[idx].clone();
            idx += 1;
            self.file = file;
            let slots: Vec<(String, Ty)> = match made.get(&init) {
                Some(instance) => {
                    self.a.proto_parents.insert(class.clone(), self.a.proto_parents[instance].clone());
                    if let Some(accs) = site_accessors.get(instance).cloned() {
                        for acc in accs {
                            self.install_proto_accessor(&class, &acc);
                            self.proto_plan.accessors.push((class.clone(), acc));
                        }
                    }
                    self.a.classes[instance].fields.iter().map(|f| (f.name.clone(), f.ty.clone())).collect()
                }
                None => {
                    if let Some((psym, pfile, pdecl, pbinding, pinit)) = self.helper_proto_parent(init) {
                        let parent_class = match protos.iter().find(|(s, ..)| *s == psym) {
                            Some((_, existing, ..)) => existing.clone(),
                            None => {
                                let created = self.proto_class(psym, pfile, pdecl, pbinding, pinit);
                                for entry in std::mem::take(&mut self.proto_plan.protos) {
                                    protos.push(entry);
                                }
                                created
                            }
                        };
                        if parent_class != class {
                            self.a.proto_parents.insert(class.clone(), parent_class);
                        }
                    }
                    let mut slots = self.checked_properties(binding, Span::default());
                    let def_call = {
                        let unit = self.graph.unit(self.file);
                        unit.local_node_id(init).and_then(|local| {
                            let AstKind::CallExpression(c) = unit.semantic.nodes().kind(local) else {
                                return None;
                            };
                            is_object_define_properties(c).then_some(c)
                        })
                    };
                    if let Some(def_call) = def_call {
                        if let Some(base_expr) = def_call.arguments.first().and_then(|a| a.as_expression()) {
                            let base_inner = base_expr.without_parentheses();
                            if let Some(instance) = made.get(&base_inner.node_id()) {
                                let parent = self.a.proto_parents[instance].clone();
                                if parent != class {
                                    self.a.proto_parents.insert(class.clone(), parent);
                                }
                                if let Some(accs) = site_accessors.get(instance).cloned() {
                                    for acc in accs {
                                        self.install_proto_accessor(&class, &acc);
                                        self.proto_plan.accessors.push((class.clone(), acc));
                                    }
                                }
                                let base_fields: Vec<(String, Ty)> = self.a.classes[instance]
                                    .fields
                                    .iter()
                                    .map(|f| (f.name.clone(), f.ty.clone()))
                                    .collect();
                                for (name, ty) in base_fields {
                                    if let Some(existing) = slots.iter_mut().find(|(n, _)| *n == name) {
                                        existing.1 = ty;
                                    } else {
                                        slots.push((name, ty));
                                    }
                                }
                            } else if let Expression::CallExpression(base_c) = base_inner
                                && let Some((p_id, _)) = create_argument(base_c)
                                && let Some(psym) = self.sym_of(p_id)
                                && let Some((pfile, pdecl, pbinding, pinit)) = self.module_const(psym)
                            {
                                let parent_class = match protos.iter().find(|(s, ..)| *s == psym) {
                                    Some((_, existing, ..)) => existing.clone(),
                                    None => {
                                        let created = self.proto_class(psym, pfile, pdecl, pbinding, pinit);
                                        for entry in std::mem::take(&mut self.proto_plan.protos) {
                                            protos.push(entry);
                                        }
                                        created
                                    }
                                };
                                if parent_class != class {
                                    self.a.proto_parents.insert(class.clone(), parent_class);
                                }
                            } else if let Expression::ObjectExpression(_) = base_inner {
                                for acc in self.proto_object_accessors(base_inner.node_id()) {
                                    self.install_proto_accessor(&class, &acc);
                                    self.proto_plan.accessors.push((class.clone(), acc));
                                }
                                let lits = self.proto_object_literals(base_inner.node_id(), 0);
                                for (name, ty) in self.checked_properties(base_inner.node_id(), base_inner.span()) {
                                    let ty = lits.get(&name).cloned().unwrap_or(ty);
                                    if let Some(existing) = slots.iter_mut().find(|(n, _)| *n == name) {
                                        existing.1 = ty;
                                    } else {
                                        slots.push((name, ty));
                                    }
                                }
                            }
                        }
                        if let Some(desc_expr) = def_call.arguments.get(1).and_then(|a| a.as_expression())
                            && let Expression::ObjectExpression(desc_map) = desc_expr.without_parentheses()
                        {
                            let mut writes: Vec<Write> = Vec::new();
                            let mut accs: Vec<ProtoAccessor> = Vec::new();
                            for p in &desc_map.properties {
                                let ObjectPropertyKind::ObjectProperty(pr) = p else { continue };
                                let Some(name) = self.key_name(&pr.key) else { continue };
                                let Expression::ObjectExpression(d) = pr.value.without_parentheses() else { continue };
                                self.extract_descriptor(name, d, &mut writes, &mut accs);
                            }
                            for acc in accs {
                                self.install_proto_accessor(&class, &acc);
                                self.proto_plan.accessors.push((class.clone(), acc));
                            }
                            for w in writes {
                                let ty = w.lit.unwrap_or(w.ty);
                                if let Some(existing) = slots.iter_mut().find(|(n, _)| *n == w.name) {
                                    existing.1 = ty;
                                } else {
                                    slots.push((w.name, ty));
                                }
                            }
                        }
                    } else {
                        for acc in self.proto_object_accessors(init) {
                            self.install_proto_accessor(&class, &acc);
                            self.proto_plan.accessors.push((class.clone(), acc));
                        }
                        let lits = self.proto_object_literals(init, 0);
                        if !lits.is_empty() {
                            for (name, ty) in &mut slots {
                                if let Some(lit) = lits.get(name) {
                                    *ty = lit.clone();
                                }
                            }
                        }
                    }
                    slots
                }
            };
            let adjusted: Vec<(String, Ty)> = slots
                .into_iter()
                .map(|(name, ty)| {
                    let ty = match ty {
                        Ty::Fn(sig) => {
                            let mut sig = method_receiver(Arc::unwrap_or_clone(sig));
                            // A shared base prototype whose `[Symbol.iterator]()` returns
                            // `new SingleShotGen(this)` (e.g. Option/Result `CommonProto`)
                            // binds `T` to the prototype's own shape, which lacks subclass
                            // fields (`_tag`, `value`, etc.); widen to `any` like `EffectProto`
                            // so derived classes (`NoneProto.object`, `SomeImpl`, `FailureImpl`,
                            // `SuccessImpl`) satisfy `OptionIterator` / `ResultIterator`.
                            if name == crate::infer::ITERATOR
                                && let Ty::Class(ret_cls) = sig.ret.inner()
                                && (ret_cls == "SingleShotGen"
                                    || self
                                        .a
                                        .class_origin
                                        .get(ret_cls)
                                        .is_some_and(|(orig, _)| orig == "SingleShotGen"))
                            {
                                sig.ret = Ty::Any;
                            }
                            Ty::Fn(Arc::new(sig))
                        }
                        ty => ty,
                    };
                    (name, ty)
                })
                .collect();
            let info = self.a.classes.get_mut(&class).expect("registered");
            for (name, ty) in adjusted {
                if info.getters.contains_key(&name) || info.setters.contains_key(&name) {
                    continue;
                }
                info.proto.push(Field { optional: false, name, ty, repr: Repr::F64 });
            }
        }
        self.propagate_proto_accessors();
        // Seed missing data fields declared on explicit `const self: Target = Object.create(P)`
        // annotations (e.g. `ContextImpl.baseHits`), and align `~effect/*` variance-object
        // brand slots with `readonly [TypeId]: "~effect/..."` target interfaces (e.g. `Logger`).
        for cs in created_sites {
            self.file = cs.file;
            if let Some(target_idx) = cs.explicit_target
                && let Some(tfields) = self.a.shapes.get(target_idx as usize).map(|s| s.fields.clone())
            {
                for tf in tfields {
                    if matches!(tf.ty.inner(), Ty::Fn(_))
                        || tf.name.starts_with('~')
                        || tf.name.starts_with("@@")
                    {
                        continue;
                    }
                    let present = self.a.classes.get(&cs.class).is_some_and(|ci| {
                        ci.field(&tf.name).is_some()
                            || ci.methods.contains_key(&tf.name)
                            || ci.getters.contains_key(&tf.name)
                            || ci.setters.contains_key(&tf.name)
                    }) || self.a.proto_slot(&cs.class, &tf.name).is_some();
                    if !present
                        && let Some(ci) = self.a.classes.get_mut(&cs.class)
                    {
                        ci.fields.push(Field {
                            optional: tf.optional,
                            name: tf.name,
                            ty: tf.ty,
                            repr: Repr::F64,
                        });
                    }
                }
            }
            let target_idx = cs.explicit_target.or_else(|| self.enclosing_target_shape(cs.declarator, false));
            self.align_proto_variance_brands(&cs.class, &cs.proto, target_idx);
        }
    }

    /// Align `~effect/*` variance-object brand slots inherited from `proto_parent`
    /// with `readonly [TypeId]: "~effect/..."` string-literal brand slots on
    /// `target_idx` (e.g. `Logger`, local classes with `local_proto_parents`).
    pub(super) fn align_proto_variance_brands(&mut self, class: &str, proto_parent: &str, target_idx: Option<u32>) {
        let Some(target_idx) = target_idx else { return };
        let mut variance_brands: Vec<String> = Vec::new();
        let mut seen: HashSet<String> = HashSet::default();
        let mut cur = Some(proto_parent.to_string());
        while let Some(p) = cur {
            if !seen.insert(p.clone()) {
                break;
            }
            if let Some(ci) = self.a.classes.get(&p) {
                for f in &ci.proto {
                    if f.name.starts_with("~effect/")
                        && !variance_brands.contains(&f.name)
                        && matches!(
                            f.ty.inner(),
                            Ty::Shape(vi) if self.a.shapes.get(*vi as usize).is_some_and(|s| {
                                !s.fields.is_empty()
                                    && s.fields.iter().all(|sf| sf.name.starts_with('_') || matches!(sf.ty.inner(), Ty::Fn(_)))
                            })
                        )
                    {
                        variance_brands.push(f.name.clone());
                    }
                }
            }
            cur = self.a.proto_parents.get(&p).cloned();
        }
        for brand in variance_brands {
            let wants_lit = self
                .a
                .shapes
                .get(target_idx as usize)
                .and_then(|s| s.field(&brand))
                .is_some_and(|(_, f)| matches!(&f.ty, Ty::StrLit(lit) if lit == &brand));
            if wants_lit
                && let Some(ci) = self.a.classes.get_mut(class)
                && !ci.proto.iter().any(|p| p.name == brand)
            {
                ci.proto.push(Field {
                    optional: false,
                    name: brand.clone(),
                    ty: Ty::StrLit(brand),
                    repr: Repr::F64,
                });
            }
        }
    }

    /// Extract `get`/`set` accessor definitions written directly on a
    /// prototype object literal (e.g. `const Proto = { get mapUnsafe() { ... } }`).
    fn proto_object_accessors(&mut self, init: NodeId) -> Vec<ProtoAccessor> {
        let mut out: Vec<ProtoAccessor> = Vec::new();
        let unit = self.graph.unit(self.file);
        let Some(local) = unit.local_node_id(init) else {
            return out;
        };
        let AstKind::ObjectExpression(obj) = unit.semantic.nodes().kind(local) else {
            return out;
        };
        for prop in &obj.properties {
            let ObjectPropertyKind::ObjectProperty(p) = prop else {
                continue;
            };
            let is_get = match p.kind {
                PropertyKind::Get => true,
                PropertyKind::Set => false,
                PropertyKind::Init => continue,
            };
            let Expression::FunctionExpression(fe) = p.value.without_parentheses() else {
                continue;
            };
            let Some(name) = self.key_name(&p.key) else {
                continue;
            };
            let fnode = fe.node_id();
            if let Some(existing) = out.iter_mut().find(|a| a.name == name) {
                if is_get {
                    existing.getter = Some(fnode);
                } else {
                    existing.setter = Some(fnode);
                }
            } else {
                out.push(ProtoAccessor {
                    file: self.file,
                    name,
                    getter: is_get.then_some(fnode),
                    setter: (!is_get).then_some(fnode),
                });
            }
        }
        out
    }

    /// Extract literal property types (string/boolean/integer literals, including
    /// those spread from module-level `const` object literals like `...Proto` in
    /// `ProtoUtc`/`ProtoZoned`) from a prototype object literal initializer.
    fn proto_object_literals(&mut self, init: NodeId, depth: u8) -> HashMap<String, Ty> {
        let mut out: HashMap<String, Ty> = HashMap::default();
        if depth > 4 {
            return out;
        }
        let unit = self.graph.unit(self.file);
        let Some(local) = unit.local_node_id(init) else {
            return out;
        };
        let AstKind::ObjectExpression(obj) = unit.semantic.nodes().kind(local) else {
            return out;
        };
        for prop in &obj.properties {
            match prop {
                ObjectPropertyKind::SpreadProperty(sp) => {
                    if let Expression::Identifier(id) = crate::infer::cast_inner(&sp.argument)
                        && let Some(sym) = self.sym_of(id)
                        && let Some((pfile, _, _, pinit)) = self.module_const(self.a.aliased(sym))
                    {
                        let save = self.file;
                        self.file = pfile;
                        let spread_lits = self.proto_object_literals(pinit, depth + 1);
                        self.file = save;
                        out.extend(spread_lits);
                    }
                }
                ObjectPropertyKind::ObjectProperty(p) if p.kind == PropertyKind::Init => {
                    let Some(name) = self.key_name(&p.key) else {
                        continue;
                    };
                    let val = crate::infer::cast_inner(&p.value);
                    let lit = self.checked_literal(val.node_id(), val.span()).or_else(|| match val {
                        Expression::StringLiteral(s) => Some(Ty::StrLit(s.value.as_str().to_string())),
                        Expression::BooleanLiteral(b) => Some(Ty::BoolLit(b.value)),
                        Expression::NumericLiteral(n)
                            if n.value.fract() == 0.0
                                && n.value.is_finite()
                                && n.value >= i64::MIN as f64
                                && n.value <= i64::MAX as f64 =>
                        {
                            Some(Ty::NumSet(vec![n.value as i64]))
                        }
                        _ => None,
                    });
                    if let Some(lit) = lit {
                        out.insert(name, lit);
                    } else {
                        out.remove(&name);
                    }
                }
                _ => {}
            }
        }
        out
    }

    /// Install a getter/setter pair from an `Object.create(P, descriptors)` or
    /// `Object.defineProperty(..., key, { get, set })` descriptor onto `cname`.
    fn install_proto_accessor(&mut self, cname: &str, acc: &ProtoAccessor) {
        let save_file = self.file;
        self.file = acc.file;
        let unit = self.graph.unit(acc.file);
        if let Some(node) = acc.getter
            && let Some(local) = unit.local_node_id(node)
            && let AstKind::Function(fe) = unit.semantic.nodes().kind(local)
        {
            let ll_name = format!("@ts.{cname}.get${}", crate::infer::symbolic(&acc.name));
            let ret = fe
                .return_type
                .as_ref()
                .map(|a| self.resolve(&a.type_annotation))
                .or_else(|| {
                    let lowered = self.checked_lowered(fe.node_id(), fe.span)?;
                    match lowered.inner() {
                        Ty::Fn(sig) if !matches!(sig.ret, Ty::Error | Ty::Void) => Some(sig.ret.clone()),
                        _ => None,
                    }
                })
                .unwrap_or_else(|| {
                    self.pending_getters.push((
                        cname.to_string(),
                        acc.name.clone(),
                        acc.file,
                        fe.span,
                    ));
                    Ty::Error
                });
            let sig = FnSig {
                function_kind: crate::ty::FunctionKind::NonConstructor,
                reads_arguments: false,
                min_args: 0,
                rest: false,
                is_async: false,
                is_generator: false,
                yields: Ty::Void,
                sent: Ty::Unknown,
                ll_name,
                params: Vec::new(),
                ret,
                param_repr: Vec::new(),
                ret_repr: Repr::F64,
                receiver: None,
                properties: None,
                predicate: None,
            };
            if let Some(info) = self.a.classes.get_mut(cname) {
                info.fields.retain(|f| f.name != acc.name);
                info.proto.retain(|f| f.name != acc.name);
                info.getters.insert(acc.name.clone(), sig);
            }
            self.a.class_mixins.entry(cname.to_string()).or_default().push(MixinMember {
                file: acc.file,
                name: acc.name.clone(),
                kind: MixinMemberKind::Get,
                node,
            });
        }
        if let Some(node) = acc.setter
            && let Some(local) = unit.local_node_id(node)
            && let AstKind::Function(fe) = unit.semantic.nodes().kind(local)
        {
            let ll_name = format!("@ts.{cname}.set${}", crate::infer::symbolic(&acc.name));
            let checked_params = self.checked_lowered(fe.node_id(), fe.span).and_then(|t| match t.inner() {
                Ty::Fn(sig) => Some(sig.params.clone()),
                _ => None,
            });
            let mut params = Vec::new();
            for (i, item) in fe.params.items.iter().enumerate() {
                let pty = item
                    .type_annotation
                    .as_ref()
                    .map(|a| self.resolve(&a.type_annotation))
                    .or_else(|| checked_params.as_ref().and_then(|ps| ps.get(i).cloned()))
                    .unwrap_or(Ty::Unknown);
                params.push(pty);
            }
            let n = params.len();
            let sig = FnSig {
                function_kind: crate::ty::FunctionKind::NonConstructor,
                reads_arguments: false,
                min_args: n,
                rest: false,
                is_async: false,
                is_generator: false,
                yields: Ty::Void,
                sent: Ty::Unknown,
                ll_name,
                params,
                ret: Ty::Void,
                param_repr: vec![Repr::F64; n],
                ret_repr: Repr::F64,
                receiver: None,
                properties: None,
                predicate: None,
            };
            if let Some(info) = self.a.classes.get_mut(cname) {
                info.fields.retain(|f| f.name != acc.name);
                info.proto.retain(|f| f.name != acc.name);
                info.setters.insert(acc.name.clone(), sig);
            }
            self.a.class_mixins.entry(cname.to_string()).or_default().push(MixinMember {
                file: acc.file,
                name: acc.name.clone(),
                kind: MixinMemberKind::Set,
                node,
            });
        }
        self.file = save_file;
    }

    /// Propagate prototype descriptor getters/setters down `proto_parents`
    /// chains so instances (`OverlayProto.object`, `SomeImpl`, etc.) inherit
    /// accessors defined on their prototype class.
    ///
    /// Each instance class gets an accessor of its own, compiled from the same
    /// function with `this` that class: the body runs on whatever object it is
    /// read through, and an instance is laid out nothing like its prototype.
    /// One body with `this` the prototype read `this.value` off a class that
    /// has no `value`, which folded to `undefined`, and was handed instances of
    /// every class under it as though they were that one.
    fn propagate_proto_accessors(&mut self) {
        let children: Vec<String> = self.a.proto_parents.keys().cloned().collect();
        for child in children {
            let mut chain: Vec<String> = Vec::new();
            let mut cur = self.a.proto_parents.get(&child).cloned();
            while let Some(p) = cur {
                if chain.contains(&p) || p == child {
                    break;
                }
                cur = self.a.proto_parents.get(&p).cloned();
                chain.push(p);
            }
            for ancestor in chain {
                let Some((getters, setters)) = self
                    .a
                    .classes
                    .get(&ancestor)
                    .map(|ci| (ci.getters.clone(), ci.setters.clone()))
                else {
                    continue;
                };
                // The function each inherited accessor was written as, where
                // the ancestor holds it as a mixin member of its own.
                let written = |me: &Self, kind: MixinMemberKind, name: &str| -> Option<MixinMember> {
                    me.a.class_mixins.get(&ancestor)?.iter()
                        .find(|m| m.kind == kind && m.name == name)
                        .cloned()
                };
                let mut own: Vec<(String, Option<MixinMember>, bool, FnSig)> = Vec::new();
                {
                    let Some(info) = self.a.classes.get(&child) else { break };
                    for (name, sig) in &getters {
                        if info.field(name).is_none()
                            && !info.getters.contains_key(name)
                            && !info.methods.contains_key(name)
                        {
                            own.push((name.clone(), written(self, MixinMemberKind::Get, name), true, sig.clone()));
                        }
                    }
                    for (name, sig) in &setters {
                        if info.field(name).is_none()
                            && !info.setters.contains_key(name)
                            && !info.methods.contains_key(name)
                        {
                            own.push((name.clone(), written(self, MixinMemberKind::Set, name), false, sig.clone()));
                        }
                    }
                }
                for (name, member, is_get, mut sig) in own {
                    // An accessor the ancestor only inherited, with no
                    // function of its own here to compile again, stays shared.
                    if let Some(member) = member {
                        let half = if is_get { "get" } else { "set" };
                        sig.ll_name = format!("@ts.{child}.{half}${}", crate::infer::symbolic(&name));
                        self.proto_plan.accessors.push((child.clone(), ProtoAccessor {
                            file: member.file,
                            name: name.clone(),
                            getter: is_get.then_some(member.node),
                            setter: (!is_get).then_some(member.node),
                        }));
                        self.a.class_mixins.entry(child.clone()).or_default().push(member);
                    }
                    let Some(info) = self.a.classes.get_mut(&child) else { break };
                    if is_get {
                        info.getters.insert(name, sig);
                    } else {
                        info.setters.insert(name, sig);
                    }
                }
            }
        }
    }

    /// Type-check getter and setter bodies installed by prototype descriptors
    /// (`Object.create(P, descriptors)` and `Object.defineProperty(..., k, { get })`).
    pub(super) fn tc_proto_accessors(&mut self) {
        let accessors = std::mem::take(&mut self.proto_plan.accessors);
        if accessors.is_empty() {
            return;
        }
        let save_file = self.file;
        for (cname, acc) in accessors {
            self.file = acc.file;
            let unit = self.graph.unit(acc.file);
            let default_this = self
                .a
                .proto_parents
                .iter()
                .find_map(|(child, parent)| (parent == &cname).then(|| Ty::Class(child.clone())))
                .unwrap_or_else(|| Ty::Class(cname.clone()));
            let check_fn = |me: &mut Self, node: NodeId, sig: FnSig, fn_key: FnKey| {
                let Some(local) = unit.local_node_id(node) else { return };
                let AstKind::Function(f) = unit.semantic.nodes().kind(local) else { return };
                let Some(body) = &f.body else { return };
                let this_ty = me
                    .declared_receiver(f.this_param.as_deref())
                    .unwrap_or_else(|| default_this.clone());
                me.enter_arguments(sig.reads_arguments, &sig.params, sig.rest, f.span);
                me.this_sym.push(this_ty);
                me.cur_class = Some(cname.clone());
                me.bind_params(&f.params, &sig.params);
                let prev = me.cur_fn.replace(fn_key);
                let prev_yield = me.yield_ty.take();
                let prev_async = std::mem::replace(&mut me.in_async, sig.is_async);
                me.tc_seq(&body.statements);
                me.yield_ty = prev_yield;
                me.in_async = prev_async;
                me.cur_fn = prev;
                me.cur_class = None;
                me.this_sym.pop();
                me.binds_arguments.pop();
            };
            if let Some(node) = acc.getter
                && let Some(sig) = self.a.classes.get(&cname).and_then(|ci| ci.getters.get(&acc.name)).cloned()
            {
                check_fn(self, node, sig, FnKey::Method(cname.clone(), format!("$get.{}", acc.name)));
            }
            if let Some(node) = acc.setter
                && let Some(sig) = self.a.classes.get(&cname).and_then(|ci| ci.setters.get(&acc.name)).cloned()
            {
                check_fn(self, node, sig, FnKey::Method(cname.clone(), format!("$set.{}", acc.name)));
            }
        }
        self.file = save_file;
    }

    /// If `init` is a call to a helper function that constructs and returns a
    /// prototype object by spreading a module `const` (e.g.
    /// `makePrimitiveProto(...)` returning `{ ...EffectProto, ... } as any`)
    /// or calling `Object.create(Parent)`, return that parent prototype's
    /// `(sym, file, declarator, binding, init)`.
    fn helper_proto_parent(&self, init: NodeId) -> Option<(SymbolId, FileId, NodeId, NodeId, NodeId)> {
        let unit = self.graph.unit(self.file);
        let local = unit.local_node_id(init)?;
        let AstKind::CallExpression(call) = unit.semantic.nodes().kind(local) else {
            return None;
        };
        let (fn_file, ret_expr): (FileId, &'a Expression<'a>) = match call.callee.without_parentheses() {
            Expression::Identifier(id) => {
                if let Some(g) = self.generic_fns[self.file as usize].get(id.name.as_str()) {
                    let expr = match g.decl {
                        GenericSyntax::Fn(f) => single_return_expr(f.body.as_deref()?)?,
                        GenericSyntax::Arrow(a) => arrow_return_expr(a)?,
                        _ => return None,
                    };
                    (g.file, expr)
                } else {
                    let sym = self.a.aliased(self.sym_of(id)?);
                    self.resolve_fn_return_expr(sym)?
                }
            }
            Expression::StaticMemberExpression(m) => {
                let Expression::Identifier(ns) = m.object.without_parentheses() else {
                    return None;
                };
                let dep_file = self.namespace_file(ns)?;
                let export = self.exports[dep_file as usize].get(m.property.name.as_str())?;
                if let Some(g) = &export.generic_fn {
                    let expr = match g.decl {
                        GenericSyntax::Fn(f) => single_return_expr(f.body.as_deref()?)?,
                        GenericSyntax::Arrow(a) => arrow_return_expr(a)?,
                        _ => return None,
                    };
                    (g.file, expr)
                } else {
                    let sym = export.var?;
                    self.resolve_fn_return_expr(self.a.aliased(sym))?
                }
            }
            _ => return None,
        };
        let inner = crate::infer::cast_inner(ret_expr);
        let spread_id = match inner {
            Expression::ObjectExpression(o) => o.properties.iter().find_map(|p| {
                let ObjectPropertyKind::SpreadProperty(sp) = p else { return None };
                match crate::infer::cast_inner(&sp.argument) {
                    Expression::Identifier(id) => Some(id),
                    _ => None,
                }
            })?,
            Expression::CallExpression(c) => {
                if let Some((p, _)) = create_argument(c) {
                    p
                } else if is_object_assign(c)
                    && let Some(first) = c.arguments.first().and_then(|a| a.as_expression())
                    && let Expression::CallExpression(inner_c) = first.without_parentheses()
                    && let Some((p, _)) = create_argument(inner_c)
                {
                    p
                } else {
                    return None;
                }
            }
            _ => return None,
        };
        let fn_unit = self.graph.unit(fn_file);
        let local_sym = fn_unit
            .semantic
            .scoping()
            .get_reference(spread_id.reference_id.get()?)
            .symbol_id()?;
        let spread_sym = self.a.aliased(SymbolId::from_usize(fn_unit.sym_base + local_sym.index()));
        let (pfile, pdecl, pbinding, pinit) = self.module_const(spread_sym)?;
        Some((spread_sym, pfile, pdecl, pbinding, pinit))
    }

    fn resolve_fn_return_expr(&self, sym: SymbolId) -> Option<(FileId, &'a Expression<'a>)> {
        let i = sym.index();
        let (file, unit) = self.graph.units.iter().enumerate().rev().find(|(_, u)| i >= u.sym_base)?;
        let local = SymbolId::from_usize(i - unit.sym_base);
        let scoping = unit.semantic.scoping();
        if local.index() >= scoping.symbols_len() {
            return None;
        }
        let declared = scoping.symbol_declaration(local);
        let expr = match unit.semantic.nodes().kind(declared) {
            AstKind::Function(f) => single_return_expr(f.body.as_deref()?)?,
            AstKind::VariableDeclarator(d) => match crate::infer::cast_inner(d.init.as_ref()?) {
                Expression::ArrowFunctionExpression(a) => arrow_return_expr(a)?,
                Expression::FunctionExpression(f) => single_return_expr(f.body.as_deref()?)?,
                _ => return None,
            },
            _ => return None,
        };
        Some((file as FileId, expr))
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
            let is_this = match &a.left {
                AssignmentTarget::StaticMemberExpression(m) => matches!(m.object, Expression::ThisExpression(_)),
                AssignmentTarget::ComputedMemberExpression(m) => matches!(m.object, Expression::ThisExpression(_)),
                _ => false,
            };
            if !is_this {
                continue;
            }
            let owner = nodes.ancestor_ids(at).find(|&n| matches!(nodes.kind(n), AstKind::Function(_)));
            if owner != Some(local) {
                continue;
            }
            let name = match &a.left {
                AssignmentTarget::StaticMemberExpression(m) => m.property.name.to_string(),
                AssignmentTarget::ComputedMemberExpression(m) => {
                    let Some(name) = self.key_name_of(&m.expression) else { continue };
                    name
                }
                _ => unreachable!(),
            };
            let statement = nodes.parent_id(at);
            let always = matches!(nodes.kind(statement), AstKind::ExpressionStatement(_))
                && matches!(nodes.parent_kind(statement), AstKind::FunctionBody(_))
                && nodes.parent_id(nodes.parent_id(statement)) == local;
            let Some(ty) = self.checked_lowered(a.right.node_id(), a.right.span()) else { continue };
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

    fn extract_descriptor(
        &mut self,
        prop_name: String,
        desc: &'a ObjectExpression<'a>,
        writes: &mut Vec<Write>,
        accessors: &mut Vec<ProtoAccessor>,
    ) {
        let mut getter: Option<NodeId> = None;
        let mut setter: Option<NodeId> = None;
        let mut value_expr: Option<&'a Expression<'a>> = None;
        for p in &desc.properties {
            let ObjectPropertyKind::ObjectProperty(pr) = p else { continue };
            let Some(k) = pr.key.static_name() else { continue };
            match k.as_ref() {
                "get" => {
                    if let Expression::FunctionExpression(fe) = pr.value.without_parentheses()
                        && fe.body.is_some()
                    {
                        getter = Some(fe.node_id());
                    }
                }
                "set" => {
                    if let Expression::FunctionExpression(fe) = pr.value.without_parentheses()
                        && fe.body.is_some()
                    {
                        setter = Some(fe.node_id());
                    }
                }
                "value" => {
                    value_expr = Some(&pr.value);
                }
                _ => {}
            }
        }
        if getter.is_some() || setter.is_some() {
            accessors.push(ProtoAccessor {
                file: self.file,
                name: prop_name,
                getter,
                setter,
            });
        } else if let Some(v) = value_expr {
            let ty = self.checked_lowered(v.node_id(), v.span()).unwrap_or(Ty::Unknown);
            let lit = self.checked_literal(v.node_id(), v.span());
            writes.push(Write { name: prop_name, ty, lit, span: v.span(), always: true });
        }
    }

    /// What a program puts on the object `Object.create` made at `at`, and
    /// the node of the expression whose value the object then is. That is
    /// the call, or the `Object.assign(Object.create(P), ...)` and/or
    /// `Object.defineProperty(..., k, { get })` around it whose sources are
    /// its first properties; after those, `const o =` and then `o.name = value`
    /// anywhere the binding reaches, in the order written. A write is `always`
    /// where it is a statement of the list declaring `o`, which makes it a
    /// property every object made here has.
    fn created_writes(
        &mut self,
        at: oxc_syntax::node::NodeId,
        descriptors: Option<&'a ObjectExpression<'a>>,
    ) -> CreatedWrites {
        let sem = self.sem();
        let nodes = sem.nodes();
        let scoping = sem.scoping();
        let mut out: Vec<Write> = Vec::new();
        let mut accessors: Vec<ProtoAccessor> = Vec::new();
        let AstKind::CallExpression(create) = nodes.kind(at) else { unreachable!("a call") };
        if let Some(desc_map) = descriptors {
            for p in &desc_map.properties {
                let ObjectPropertyKind::ObjectProperty(pr) = p else { continue };
                let Some(name) = self.key_name(&pr.key) else { continue };
                let Expression::ObjectExpression(d) = pr.value.without_parentheses() else { continue };
                self.extract_descriptor(name, d, &mut out, &mut accessors);
            }
        }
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
                        let val = crate::infer::cast_inner(&p.value);
                        let lit = self.checked_literal(val.node_id(), val.span()).or_else(|| match val {
                            Expression::StringLiteral(s) => Some(Ty::StrLit(s.value.as_str().to_string())),
                            Expression::BooleanLiteral(b) => Some(Ty::BoolLit(b.value)),
                            Expression::NumericLiteral(n)
                                if n.value.fract() == 0.0
                                    && n.value.is_finite()
                                    && n.value >= i64::MIN as f64
                                    && n.value <= i64::MAX as f64 =>
                            {
                                Some(Ty::NumSet(vec![n.value as i64]))
                            }
                            _ => None,
                        });
                        if let Some(t) = lit {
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
        loop {
            let parent = nodes.parent_id(made.0);
            let AstKind::CallExpression(def) = nodes.kind(parent) else { break };
            let Some((target, key_expr, desc)) = super::define_property_call(def) else { break };
            if target.without_parentheses().node_id() != made.1 {
                break;
            }
            if let Expression::StaticMemberExpression(m) = def.callee.without_parentheses()
                && let Expression::Identifier(obj) = &m.object
                && self.sym_of(obj).is_some()
            {
                break;
            }
            let Some(prop_name) = self.key_name_of(key_expr) else { break };
            self.extract_descriptor(prop_name, desc, &mut out, &mut accessors);
            self.a.proto_defines.insert(def.node_id());
            made = (parent, def.node_id());
        }
        let mut written: Vec<Write> = Vec::new();
        let declarator = nodes.parent_id(made.0);
        let explicit_target = self.enclosing_target_shape(declarator, true);
        let mut inferred_target: Option<Option<u32>> = None;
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
                let obj = match &a.left {
                    AssignmentTarget::StaticMemberExpression(m) => &m.object,
                    AssignmentTarget::ComputedMemberExpression(m) => &m.object,
                    _ => continue,
                };
                let Expression::Identifier(o) = obj else { continue };
                if o.reference_id.get() != Some(r) {
                    continue;
                }
                let name = match &a.left {
                    AssignmentTarget::StaticMemberExpression(m) => m.property.name.to_string(),
                    AssignmentTarget::ComputedMemberExpression(m) => {
                        let Some(name) = self.key_name_of(&m.expression) else { continue };
                        name
                    }
                    _ => unreachable!(),
                };
                let statement = nodes.parent_id(assign);
                let always = matches!(nodes.kind(statement), AstKind::ExpressionStatement(_)) && nodes.parent_id(statement) == list;
                let bare_map_or_set = match a.right.without_parentheses() {
                    Expression::NewExpression(ne) if ne.type_arguments.is_none() => {
                        match ne.callee.without_parentheses() {
                            Expression::Identifier(id) if id.name == "Map" => Some(true),
                            Expression::Identifier(id) if id.name == "Set" => Some(false),
                            _ => None,
                        }
                    }
                    _ => None,
                };
                let mut ty = self.checked_lowered(a.right.node_id(), a.right.span());
                let needs_target_container = bare_map_or_set.is_some()
                    && match &ty {
                        None => true,
                        Some(Ty::Map(k, v)) => matches!(k.inner(), Ty::Any | Ty::Unknown) && matches!(v.inner(), Ty::Any | Ty::Unknown),
                        Some(Ty::Set(e)) => matches!(e.inner(), Ty::Any | Ty::Unknown),
                        _ => false,
                    };
                if needs_target_container {
                    let target = *inferred_target.get_or_insert_with(|| {
                        explicit_target.or_else(|| self.enclosing_target_shape(declarator, false))
                    });
                    if let Some(tidx) = target
                        && let Some((_, f)) = self.a.shapes.get(tidx as usize).and_then(|s| s.field(&name))
                    {
                        let matches_kind = matches!(
                            (bare_map_or_set, f.ty.inner()),
                            (Some(true), Ty::Map(..)) | (Some(false), Ty::Set(_))
                        );
                        if matches_kind {
                            ty = Some(f.ty.clone());
                        }
                    }
                }
                let Some(ty) = ty else { continue };
                let lit = self.checked_literal(a.right.node_id(), a.right.span());
                written.push(Write { name, ty, lit, span: a.right.span(), always });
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
        CreatedWrites { made: made.1, own: once, accessors, declarator, explicit_target }
    }

    /// Resolve the declared target shape of an `Object.create(P)` declarator
    /// from its explicit type annotation (`const self: Target = Object.create(P)`)
    /// or, when `!explicit_only`, from the enclosing function's return type
    /// annotation (`(): MutableHashMap<K, V> => { const self = Object.create(...); }`).
    pub(super) fn enclosing_target_shape(&mut self, declarator: NodeId, explicit_only: bool) -> Option<u32> {
        let nodes = self.sem().nodes();
        let mut enclosing_tps: Option<&'a TSTypeParameterDeclaration<'a>> = None;
        let mut enclosing_ret: Option<&'a TSType<'a>> = None;
        let mut enclosing_var_ann: Option<&'a TSType<'a>> = None;
        let mut seen_fn = false;
        for anc in nodes.ancestor_ids(declarator) {
            match nodes.kind(anc) {
                AstKind::ArrowFunctionExpression(f) if !seen_fn => {
                    seen_fn = true;
                    enclosing_tps = f.type_parameters.as_deref();
                    enclosing_ret = f.return_type.as_ref().map(|a| &a.type_annotation);
                    if enclosing_ret.is_some() {
                        break;
                    }
                }
                AstKind::Function(f) if !seen_fn => {
                    seen_fn = true;
                    enclosing_tps = f.type_parameters.as_deref();
                    enclosing_ret = f.return_type.as_ref().map(|a| &a.type_annotation);
                    if enclosing_ret.is_some() {
                        break;
                    }
                }
                AstKind::VariableDeclarator(d) if enclosing_var_ann.is_none() => {
                    enclosing_var_ann = d.type_annotation.as_ref().map(|a| &a.type_annotation);
                    if enclosing_var_ann.is_some() {
                        break;
                    }
                }
                _ => {}
            }
        }
        let ann: Option<&'a TSType<'a>> = match nodes.kind(declarator) {
            AstKind::VariableDeclarator(d) => d
                .type_annotation
                .as_ref()
                .map(|a| &a.type_annotation)
                .or_else(|| (!explicit_only).then_some(enclosing_ret).flatten()),
            _ => (!explicit_only).then_some(enclosing_ret.or(enclosing_var_ann)).flatten(),
        };
        let ann = ann?;
        let scope = enclosing_tps.map(|ps| self.own_type_params(ps));
        let pushed = scope.is_some();
        if let Some(sc) = scope {
            self.type_params.push(sc);
            self.erased_depth += 1;
        }
        let mark = self.error_mark();
        let quiet = std::mem::replace(&mut self.quiet, true);
        let ty = self.resolve(ann);
        let failed = self.error_mark() != mark;
        if failed {
            self.rollback_errors(mark);
        }
        self.quiet = quiet;
        if pushed {
            self.erased_depth -= 1;
            self.type_params.pop();
        }
        if failed {
            return None;
        }
        ty.named_shape().or_else(|| match ty.inner() {
            Ty::Fn(sig) if sig.construct => sig.ret.named_shape(),
            _ => None,
        })
    }

    /// Detect whether `self.file` is a CommonJS module (no ESM import/export
    /// statements, and either `.cjs` or writes `module.exports` / `exports.<name>`).
    pub(super) fn detect_cjs_unit(&mut self, body: &'a [Statement<'a>]) {
        let unit = self.graph.unit(self.file);
        if unit.declaration || unit.json {
            return;
        }
        let has_esm = body.iter().any(|s| {
            matches!(
                s,
                Statement::ImportDeclaration(_)
                    | Statement::ExportNamedDeclaration(_)
                    | Statement::ExportDefaultDeclaration(_)
                    | Statement::ExportAllDeclaration(_)
                    | Statement::ExportFromDeclaration(_)
                    | Statement::ExportDeclaration(_)
            )
        });
        if has_esm {
            return;
        }
        if unit.program.source_type.is_commonjs() {
            self.a.cjs_units.insert(self.file);
            return;
        }
        let mut found = false;
        walk_top_stmts(body, &mut |stmt| {
            if found {
                return;
            }
            if let Statement::ExpressionStatement(es) = stmt
                && let Expression::AssignmentExpression(a) = es.expression.without_parentheses()
                && a.operator == AssignmentOperator::Assign
                && cjs_export_target(&a.left, |id| self.sym_of(id).is_some())
            {
                found = true;
            }
        });
        if found {
            self.a.cjs_units.insert(self.file);
        }
    }

    /// Collect exports from CommonJS `module.exports = ...` and `exports.<name> = ...`
    /// assignments in `self.file`.
    pub(super) fn collect_cjs_exports(&mut self, body: &'a [Statement<'a>]) {
        let mut assigns: Vec<&'a AssignmentExpression<'a>> = Vec::new();
        walk_top_stmts(body, &mut |stmt| {
            if let Statement::ExpressionStatement(es) = stmt
                && let Expression::AssignmentExpression(a) = es.expression.without_parentheses()
                && a.operator == AssignmentOperator::Assign
                && cjs_export_target(&a.left, |id| self.sym_of(id).is_some())
            {
                assigns.push(a);
            }
        });
        for a in assigns {
            let AssignmentTarget::StaticMemberExpression(m) = &a.left else { continue };
            let is_module_exports = matches!(m.object.without_parentheses(), Expression::Identifier(id) if id.name == "module" && self.sym_of(id).is_none())
                && m.property.name == "exports";
            if is_module_exports {
                match a.right.without_parentheses() {
                    Expression::Identifier(id) => {
                        let name = id.name.as_str();
                        let e = self.local_export(name);
                        if !e.is_empty() {
                            let class_name = e.class.clone();
                            self.record_export("default", e.clone(), a.span, None);
                            if let Some(cname) = class_name
                                && let Some(es5) = self.a.es5_classes.get(&cname).cloned()
                            {
                                for alias in &es5.self_aliases {
                                    self.record_export(alias, e.clone(), a.span, None);
                                }
                            }
                        }
                    }
                    Expression::ObjectExpression(obj) => {
                        for prop in &obj.properties {
                            let ObjectPropertyKind::ObjectProperty(p) = prop else { continue };
                            let Some(exported) = p.key.static_name() else { continue };
                            if let Expression::Identifier(id) = p.value.without_parentheses() {
                                let e = self.local_export(id.name.as_str());
                                if !e.is_empty() {
                                    self.record_export(exported.as_ref(), e, p.span, None);
                                }
                            }
                        }
                    }
                    _ => {}
                }
            } else {
                // `exports.<prop> = <Ident>` or `module.exports.<prop> = <Ident>`
                let prop = m.property.name.as_str();
                if let Expression::Identifier(id) = a.right.without_parentheses() {
                    let e = self.local_export(id.name.as_str());
                    if !e.is_empty() {
                        self.record_export(prop, e, a.span, None);
                    }
                }
            }
        }
    }

    /// Discover ES5 prototype classes (`function F(...) {}` + `F.prototype.m = fn`,
    /// `new F(...)` with `this.<field> = ...`, or paired `.d.ts` `declare class F`)
    /// and null-prototype dictionary constructors (`function Events() {}` +
    /// `Events.prototype = Object.create(null)`).
    pub(super) fn declare_es5_classes(&mut self, body: &'a [Statement<'a>]) {
        if !self.graph.unit(self.file).program.source_type.is_javascript() {
            return;
        }
        let file = self.file as usize;
        struct Cand<'a> {
            local: String,
            exported_name: Option<String>,
            sym: SymbolId,
            outer_sym: Option<SymbolId>,
            iife_call: Option<NodeId>,
            func: &'a Function<'a>,
            null_proto_assign: Option<NodeId>,
            proto_obj_assign: bool,
            methods: Vec<(String, NodeId, NodeId)>,
            aliases: Vec<(String, String, NodeId)>,
            self_aliases: Vec<(String, NodeId)>,
            statics: Vec<(String, NodeId)>,
            new_called: bool,
        }
        // Map local binding names to their `export { local as exported }` alias
        // so minified bundlers (e.g. `export { R as Colord }`) match `.d.ts` names.
        let mut export_aliases: HashMap<String, String> = HashMap::default();
        for stmt in body {
            if let Statement::ExportNamedDeclaration(e) = stmt {
                for sp in &e.specifiers {
                    let loc = sp.local.name().to_string();
                    let exp = sp.exported.name().to_string();
                    if loc != exp {
                        export_aliases.entry(loc).or_insert(exp);
                    }
                }
            }
        }
        let mut cands: Vec<Cand<'a>> = Vec::new();
        let mut by_sym: HashMap<SymbolId, usize> = HashMap::default();
        let mut extra_assigns: Vec<&'a AssignmentExpression<'a>> = Vec::new();
        let collect_expr_assigns = |expr: &'a Expression<'a>, out: &mut Vec<&'a AssignmentExpression<'a>>| {
            match expr.without_parentheses() {
                Expression::AssignmentExpression(a) if a.operator == AssignmentOperator::Assign => {
                    out.push(a);
                }
                Expression::SequenceExpression(seq) => {
                    for sub in &seq.expressions {
                        if let Expression::AssignmentExpression(a) = sub.without_parentheses()
                            && a.operator == AssignmentOperator::Assign
                        {
                            out.push(a);
                        }
                    }
                }
                _ => {}
            }
        };
        for f in crate::loader::top_level(body).iter().filter_map(|t| t.as_fn()) {
            if f.r#async || f.generator || f.body.is_none() {
                continue;
            }
            let Some(id) = &f.id else { continue };
            let local = id.name.as_str().to_string();
            if self.a.class_scope[file].contains_key(&local) {
                continue;
            }
            let Some(sym) = self.binding_sym(id) else { continue };
            let idx = cands.len();
            by_sym.insert(sym, idx);
            let exported_name = export_aliases.get(&local).cloned();
            cands.push(Cand {
                local,
                exported_name,
                sym,
                outer_sym: None,
                iife_call: None,
                func: f,
                null_proto_assign: None,
                proto_obj_assign: false,
                methods: Vec::new(),
                aliases: Vec::new(),
                self_aliases: Vec::new(),
                statics: Vec::new(),
                new_called: false,
            });
        }
        // Also recognize Rollup/Terser/Babel ES5 class IIFEs:
        // `var Outer = (function() { function Inner(...) { ... } Inner.prototype.m = ...; return Inner; })()`
        // including minified `return (Inner.prototype.m = ..., Inner);` sequence returns.
        for stmt in crate::loader::top_level(body) {
            let Some(Statement::VariableDeclaration(vd)) = stmt.as_stmt() else { continue };
            for decl in &vd.declarations {
                let BindingPattern::BindingIdentifier(outer_id) = &decl.id else { continue };
                let Some(init) = &decl.init else { continue };
                let Expression::CallExpression(call) = init.without_parentheses() else { continue };
                if !call.arguments.is_empty() {
                    continue;
                }
                let stmts: &'a [Statement<'a>] = match call.callee.without_parentheses() {
                    Expression::FunctionExpression(fe)
                        if fe.params.items.is_empty() && !fe.r#async && !fe.generator =>
                    {
                        let Some(b) = &fe.body else { continue };
                        &b.statements
                    }
                    Expression::ArrowFunctionExpression(ae)
                        if ae.params.items.is_empty() && !ae.r#async =>
                    {
                        let ArrowFunctionBody::FunctionBody(b) = &ae.body else { continue };
                        &b.statements
                    }
                    _ => continue,
                };
                let Some((Statement::ReturnStatement(ret), rest)) = stmts.split_last() else { continue };
                let Some(ret_arg) = &ret.argument else { continue };
                let (returned_id, ret_prefix): (&IdentifierReference<'a>, &[Expression<'a>]) =
                    match ret_arg.without_parentheses() {
                        Expression::Identifier(id) => (id, &[]),
                        Expression::SequenceExpression(seq) => {
                            let Some((last, prefix)) = seq.expressions.split_last() else { continue };
                            let Expression::Identifier(id) = last.without_parentheses() else { continue };
                            (id, prefix)
                        }
                        _ => continue,
                    };
                let Some(inner_sym) = self.sym_of(returned_id) else { continue };
                let mut ctor_fn: Option<&'a Function<'a>> = None;
                let mut iife_assigns: Vec<&'a AssignmentExpression<'a>> = Vec::new();
                let mut valid = true;
                for st in rest {
                    match st {
                        Statement::FunctionDeclaration(f)
                            if f.id.as_ref().and_then(|id| self.binding_sym(id)) == Some(inner_sym)
                                && !f.r#async
                                && !f.generator
                                && f.body.is_some() =>
                        {
                            ctor_fn = Some(f);
                        }
                        Statement::ExpressionStatement(es) => {
                            let before = iife_assigns.len();
                            collect_expr_assigns(&es.expression, &mut iife_assigns);
                            if iife_assigns.len() == before {
                                valid = false;
                                break;
                            }
                        }
                        _ => {
                            valid = false;
                            break;
                        }
                    }
                }
                for sub in ret_prefix {
                    let before = iife_assigns.len();
                    collect_expr_assigns(sub, &mut iife_assigns);
                    if iife_assigns.len() == before {
                        valid = false;
                        break;
                    }
                }
                let Some(ctor_fn) = ctor_fn.filter(|_| valid) else { continue };
                let local = outer_id.name.as_str().to_string();
                if self.a.class_scope[file].contains_key(&local) {
                    continue;
                }
                let Some(outer_sym) = self.binding_sym(outer_id) else { continue };
                let idx = cands.len();
                by_sym.insert(inner_sym, idx);
                by_sym.insert(outer_sym, idx);
                extra_assigns.extend(iife_assigns);
                let exported_name = export_aliases.get(&local).cloned();
                cands.push(Cand {
                    local,
                    exported_name,
                    sym: inner_sym,
                    outer_sym: Some(outer_sym),
                    iife_call: Some(call.node_id()),
                    func: ctor_fn,
                    null_proto_assign: None,
                    proto_obj_assign: false,
                    methods: Vec::new(),
                    aliases: Vec::new(),
                    self_aliases: Vec::new(),
                    statics: Vec::new(),
                    new_called: false,
                });
            }
        }
        if cands.is_empty() {
            return;
        }
        // Scan all `new F(...)` calls in the file.
        for node in self.sem().nodes().iter() {
            if let AstKind::NewExpression(n) = node.kind()
                && let Expression::Identifier(id) = n.callee.without_parentheses()
                && let Some(sym) = self.sym_of(id)
                && let Some(&idx) = by_sym.get(&sym)
            {
                cands[idx].new_called = true;
            }
        }
        // Scan top-level statements (including guarded `if (...) { ... }`) for
        // `F.prototype = ...`, `F.prototype.m = ...`, and `F.prop = ...`.
        let mut assigns: Vec<&'a AssignmentExpression<'a>> = extra_assigns;
        walk_top_stmts(body, &mut |stmt| {
            if let Statement::ExpressionStatement(es) = stmt {
                collect_expr_assigns(&es.expression, &mut assigns);
            }
        });
        for a in assigns {
            let AssignmentTarget::StaticMemberExpression(m) = &a.left else { continue };
            // Case 1: `F.prototype = ...` or `F.<static> = ...`
            if let Expression::Identifier(id) = m.object.without_parentheses()
                && let Some(sym) = self.sym_of(id)
                && let Some(&idx) = by_sym.get(&sym)
            {
                let prop = m.property.name.as_str();
                if prop == "prototype" {
                    if is_object_create_null(&a.right) {
                        cands[idx].null_proto_assign = Some(a.node_id());
                    } else if matches!(a.right.without_parentheses(), Expression::Identifier(_)) {
                        cands[idx].proto_obj_assign = true;
                    }
                } else if let Expression::Identifier(rhs_id) = a.right.without_parentheses()
                    && self.sym_of(rhs_id) == Some(sym)
                {
                    cands[idx].self_aliases.push((prop.to_string(), a.node_id()));
                } else if !cands[idx].statics.iter().any(|(n, _)| n == prop) {
                    cands[idx].statics.push((prop.to_string(), a.right.node_id()));
                }
                continue;
            }
            // Case 2: `F.prototype.<prop> = ...`
            if let Expression::StaticMemberExpression(inner) = m.object.without_parentheses()
                && inner.property.name == "prototype"
                && let Expression::Identifier(id) = inner.object.without_parentheses()
                && let Some(sym) = self.sym_of(id)
                && let Some(&idx) = by_sym.get(&sym)
            {
                let mname = m.property.name.as_str().to_string();
                match a.right.without_parentheses() {
                    Expression::FunctionExpression(fe)
                        if !fe.r#async && !fe.generator && fe.body.is_some() =>
                    {
                        cands[idx].methods.push((mname, fe.node_id(), a.node_id()));
                    }
                    Expression::StaticMemberExpression(rm) => {
                        if let Expression::StaticMemberExpression(rinner) = rm.object.without_parentheses()
                            && rinner.property.name == "prototype"
                            && let Expression::Identifier(rid) = rinner.object.without_parentheses()
                            && self.sym_of(rid) == Some(sym)
                        {
                            cands[idx].aliases.push((
                                mname,
                                rm.property.name.as_str().to_string(),
                                a.node_id(),
                            ));
                        }
                    }
                    _ => {}
                }
            }
        }
        for c in cands {
            if c.proto_obj_assign {
                continue;
            }
            let empty_body = c.func.body.as_ref().is_some_and(|b| b.statements.is_empty());
            if let Some(assign_node) = c.null_proto_assign
                && empty_body
                && c.methods.is_empty()
                && c.aliases.is_empty()
            {
                self.a.null_proto_ctors.insert(c.sym);
                self.a.es5_skipped_writes.insert(assign_node);
                continue;
            }
            let has_this_fields = c
                .func
                .body
                .as_ref()
                .is_some_and(|b| !discover_js_fields_in_bodies([(&**b, true)]).is_empty());
            let declared_pair = self
                .class_typed_by(&c.local)
                .or_else(|| c.exported_name.as_deref().and_then(|n| self.class_typed_by(n)))
                .and_then(|(d, dc)| {
                    dc.id.as_ref().map(|id| (d, id.name.as_str().to_string()))
                });
            let is_es5 = !c.methods.is_empty()
                || !c.aliases.is_empty()
                || (c.new_called && has_this_fields)
                || declared_pair.is_some();
            if !is_es5 {
                continue;
            }
            let preferred = declared_pair
                .as_ref()
                .map(|(_, dn)| dn.as_str())
                .or(c.exported_name.as_deref())
                .unwrap_or(c.local.as_str());
            if crate::api::has_surface(&format!("{preferred}.prototype")) {
                self.taken.insert(preferred.to_string());
            }
            let name = self.unique(preferred);
            self.a.class_scope[file].insert(c.local.clone(), name.clone());
            if let Some((d, dn)) = declared_pair {
                let di = d as usize;
                self.a.class_scope[di].insert(dn.clone(), name.clone());
                self.generic_classes[di].remove(&dn);
                self.a.generic_class_decls[di].remove(&dn);
                self.generic_shapes[di].remove(&dn);
                self.shape_by_name[di].remove(&dn);
            }
            self.a.class_order.push(name.clone());
            self.forget_members(&name);
            self.a.classes.insert(name.clone(), blank_class(name.clone()));
            self.a.es5_ctor_syms.insert(c.sym, name.clone());
            if let Some(outer_sym) = c.outer_sym {
                self.a.ctor_values.insert(outer_sym, name.clone());
                self.a.es5_ctor_syms.insert(outer_sym, name.clone());
            }
            if let Some(call_node) = c.iife_call {
                self.a.class_inits.insert(call_node, name.clone());
            }
            for &(_, _, assign_node) in &c.methods {
                self.a.es5_skipped_writes.insert(assign_node);
            }
            for &(_, _, assign_node) in &c.aliases {
                self.a.es5_skipped_writes.insert(assign_node);
            }
            for &(_, assign_node) in &c.self_aliases {
                self.a.es5_skipped_writes.insert(assign_node);
            }
            if let Some(assign_node) = c.null_proto_assign {
                self.a.es5_skipped_writes.insert(assign_node);
            }
            self.a.es5_classes.insert(
                name,
                Es5Class {
                    file: self.file,
                    local: c.local,
                    ctor_sym: c.sym,
                    ctor_node: c.func.node_id(),
                    methods: c.methods.into_iter().map(|(m, fn_n, _)| (m, fn_n)).collect(),
                    aliases: c.aliases.into_iter().map(|(a, t, _)| (a, t)).collect(),
                    self_aliases: c.self_aliases.into_iter().map(|(p, _)| p).collect(),
                    statics: c.statics,
                },
            );
        }
    }

    /// Populate fields, constructor signature, prototype methods, aliases, and
    /// statics for every ES5 prototype class owned by `self.file`.
    pub(super) fn define_es5_classes(&mut self, _body: &'a [Statement<'a>]) {
        let owned: Vec<(String, Es5Class)> = self
            .a
            .es5_classes
            .iter()
            .filter(|(_, info)| info.file == self.file)
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        if owned.is_empty() {
            return;
        }
        for (cname, es5) in owned {
            let unit = self.graph.unit(self.file);
            let Some(ctor_local) = unit.local_node_id(es5.ctor_node) else { continue };
            let AstKind::Function(ctor_fn) = unit.semantic.nodes().kind(ctor_local) else { continue };
            let Some(ctor_body) = &ctor_fn.body else { continue };

            let declared = self
                .class_typed_by(&es5.local)
                .or_else(|| self.class_typed_by(&cname));
            let mut fields: Vec<Field> = Vec::new();
            let mut statics: Vec<Field> = Vec::new();
            let mut methods: HashMap<String, FnSig> = HashMap::default();

            // Import any `.d.ts` property / static property declarations first.
            if let Some((d, dc)) = declared {
                let save = self.file;
                self.file = d;
                let own = dc.type_parameters.as_ref().map(|ps| self.own_type_params(ps));
                let pushed = own.is_some();
                if let Some(sc) = own {
                    self.type_params.push(sc);
                }
                for el in &dc.body.body {
                    let ClassElement::PropertyDefinition(dp) = el else { continue };
                    let Some(pname) = field_name(&dp.key) else { continue };
                    let mut ty = match &dp.type_annotation {
                        Some(a) => self.resolve(&a.type_annotation),
                        None => Ty::Error,
                    };
                    if dp.optional && !dp.definite && ty != Ty::Error {
                        ty = ty.opt();
                    }
                    let target = if dp.r#static { &mut statics } else { &mut fields };
                    if !target.iter().any(|f| f.name == pname) {
                        target.push(Field { name: pname, ty, repr: Repr::F64, optional: dp.optional });
                    }
                }
                if pushed {
                    self.type_params.pop();
                }
                self.file = save;
            }

            // Constructor signature.
            let mut ctor_params: Vec<Ty> = Vec::new();
            let mut missing_ctor: Vec<(usize, Span, bool)> = Vec::new();
            for (i, p) in ctor_fn.params.items.iter().enumerate() {
                if let Some(ann) = &p.type_annotation {
                    ctor_params.push(self.resolve(&ann.type_annotation));
                } else {
                    ctor_params.push(Ty::Error);
                    missing_ctor.push((i, p.span, false));
                }
            }
            let ctor_rest = ctor_fn.params.rest.is_some();
            if let Some(rest) = &ctor_fn.params.rest {
                let i = ctor_params.len();
                if let Some(ann) = &rest.type_annotation {
                    ctor_params.push(self.resolve(&ann.type_annotation));
                } else {
                    ctor_params.push(Ty::Error);
                    missing_ctor.push((i, rest.span, true));
                }
            }
            if !missing_ctor.is_empty() {
                self.defer_ctor_params(cname.clone(), missing_ctor);
            }
            let ctor_repr = vec![Repr::F64; ctor_params.len()];
            let has_ctor = !ctor_body.statements.is_empty();

            // Collect bodies for JS `this.<field>` discovery.
            let mut bodies: Vec<(&'a FunctionBody<'a>, bool)> = vec![(ctor_body, true)];
            let mut method_fns: Vec<(String, &'a Function<'a>)> = Vec::new();
            let nodes = self.graph.unit(self.file).semantic.nodes();
            for (mname, fn_node) in &es5.methods {
                let Some(local) = self.graph.unit(self.file).local_node_id(*fn_node) else { continue };
                let AstKind::Function(f) = nodes.kind(local) else { continue };
                if let Some(mb) = &f.body {
                    bodies.push((mb, false));
                    method_fns.push((mname.clone(), f));
                }
            }
            for (fname, in_ctor) in discover_js_fields_in_bodies(bodies) {
                if !fields.iter().any(|f| f.name == fname) {
                    fields.push(Field {
                        name: fname,
                        ty: Ty::Error,
                        repr: Repr::F64,
                        optional: !in_ctor,
                    });
                }
            }
            for (sname, _) in &es5.statics {
                if !statics.iter().any(|f| f.name == *sname) {
                    statics.push(Field {
                        name: sname.clone(),
                        ty: Ty::Error,
                        repr: Repr::F64,
                        optional: false,
                    });
                }
            }

            // Prototype methods.
            for (mname, f) in method_fns {
                let mut params: Vec<Ty> = Vec::new();
                let mut missing: Vec<(usize, Span, bool)> = Vec::new();
                for (i, p) in f.params.items.iter().enumerate() {
                    if let Some(ann) = &p.type_annotation {
                        params.push(self.resolve(&ann.type_annotation));
                    } else {
                        params.push(Ty::Error);
                        missing.push((i, p.span, false));
                    }
                }
                let mut rest = f.params.rest.is_some();
                if let Some(rp) = &f.params.rest {
                    let i = params.len();
                    if let Some(ann) = &rp.type_annotation {
                        params.push(self.resolve(&ann.type_annotation));
                    } else {
                        params.push(Ty::Error);
                        missing.push((i, rp.span, true));
                    }
                }
                let reads_arguments = GenericSyntax::Fn(f).reads_arguments();
                rest = super::argument_tail(&mut params, rest, reads_arguments);
                let ll_name = format!("@ts.{cname}.{mname}");
                if !missing.is_empty() {
                    self.defer_method_params(ll_name.clone(), missing);
                }
                let param_repr = vec![Repr::F64; params.len()];
                let ret = f
                    .return_type
                    .as_ref()
                    .map(|a| self.resolve(&a.type_annotation))
                    .unwrap_or(Ty::Void);
                methods.insert(
                    mname,
                    FnSig {
                        params,
                        min_args: 0,
                        rest,
                        ret,
                        yields: Ty::Void,
                        sent: Ty::Unknown,
                        param_repr,
                        ret_repr: Repr::F64,
                        is_async: f.r#async,
                        is_generator: f.generator,
                        receiver: None,
                        reads_arguments,
                        ll_name,
                        function_kind: crate::ty::FunctionKind::NonConstructor,
                        predicate: None,
                        properties: None,
                    },
                );
            }
            for (alias, target) in &es5.aliases {
                if let Some(sig) = methods.get(target).cloned() {
                    methods.insert(alias.clone(), sig);
                }
            }

            if let Some(info) = self.a.classes.get_mut(&cname) {
                info.fields = fields;
                info.statics = statics;
                info.methods = methods;
                info.ctor = Some(ctor_params);
                info.ctor_min = 0;
                info.ctor_rest = ctor_rest;
                info.ctor_repr = ctor_repr;
                info.ctor_length = ctor_fn.params.items.len();
                info.has_ctor = has_ctor;
            }
        }
    }

    /// Statically lower prototype mixin applications onto their target classes.
    ///
    /// Recognises:
    /// - `Object.assign(Target.prototype, src1, ...)`
    /// - `Object.defineProperties(Target.prototype, Object.getOwnPropertyDescriptors(src))`
    /// - `helper(Target, src1, ...)` where `helper` is a top-level function or
    ///   method on a module-level object whose body copies properties onto
    ///   `param0.prototype` via `Object.assign` or `Object.defineProperties`.
    ///
    /// Runs after all classes and exports are defined and before
    /// `resolve_hierarchy`, so subclasses inherit mixed-in methods, accessors,
    /// and fields automatically and every mixin method is typed and compiled
    /// with `this: Target`.
    pub(super) fn apply_prototype_mixins(&mut self) {
        // 1. Discover functions and object-literal methods that copy properties
        //    onto `param0.prototype`.
        let mut fn_helpers: HashMap<SymbolId, Vec<NodeId>> = HashMap::default();
        let mut method_helpers: HashMap<(SymbolId, String), Vec<NodeId>> = HashMap::default();
        for &f in &self.code {
            self.file = f;
            let body = &self.graph.unit(f).program.body;
            for top in crate::loader::top_level(body) {
                if let Some(func) = top.as_fn()
                    && let Some(id) = &func.id
                    && let Some(sym) = self.binding_sym(id)
                {
                    let copy_calls = proto_mixin_copy_calls(func);
                    if !copy_calls.is_empty() {
                        fn_helpers.insert(sym, copy_calls);
                    }
                    continue;
                }
                let Some(Statement::VariableDeclaration(vd)) = top.as_stmt() else { continue };
                for decl in &vd.declarations {
                    let BindingPattern::BindingIdentifier(id) = &decl.id else { continue };
                    let Some(sym) = self.binding_sym(id) else { continue };
                    let Some(init) = &decl.init else { continue };
                    match init.without_parentheses() {
                        Expression::FunctionExpression(fe) => {
                            let copy_calls = proto_mixin_copy_calls(fe);
                            if !copy_calls.is_empty() {
                                fn_helpers.insert(sym, copy_calls);
                            }
                        }
                        Expression::ObjectExpression(obj) => {
                            for prop in &obj.properties {
                                let ObjectPropertyKind::ObjectProperty(p) = prop else { continue };
                                let Some(mname) = crate::infer::prop_name(&p.key) else { continue };
                                if let Expression::FunctionExpression(fe) = p.value.without_parentheses() {
                                    let copy_calls = proto_mixin_copy_calls(fe);
                                    if !copy_calls.is_empty() {
                                        method_helpers.insert((sym, mname), copy_calls);
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }

        // 2. Collect top-level mixin call sites across all evaluated modules.
        struct MixinSite<'a> {
            call_node: NodeId,
            helper_copy_calls: Vec<NodeId>,
            target_class: String,
            sources: Vec<(FileId, Option<String>, &'a ObjectExpression<'a>)>,
        }
        let mut sites: Vec<MixinSite<'a>> = Vec::new();
        for &f in &self.code {
            self.file = f;
            let body = &self.graph.unit(f).program.body;
            let mut calls: Vec<&'a CallExpression<'a>> = Vec::new();
            walk_top_stmts(body, &mut |stmt| {
                if let Statement::ExpressionStatement(es) = stmt
                    && let Expression::CallExpression(c) = es.expression.without_parentheses()
                {
                    calls.push(c);
                }
            });
            for c in calls {
                let Some((target_expr, src_args, helper_copy_calls)): Option<(
                    &'a Expression<'a>,
                    Vec<&'a Expression<'a>>,
                    Vec<NodeId>,
                )> = (|| {
                    // Pattern A: `Object.assign(Target.prototype, src1, ...)`
                    if is_object_assign(c) && c.arguments.len() >= 2 {
                        let first = c.arguments[0].as_expression()?;
                        let target = prototype_owner(first)?;
                        let mut srcs = Vec::new();
                        for arg in &c.arguments[1..] {
                            srcs.push(arg.as_expression()?);
                        }
                        return Some((target, srcs, Vec::new()));
                    }
                    // Pattern B: `Object.defineProperties(Target.prototype, Object.getOwnPropertyDescriptors(src))`
                    if is_object_define_properties(c) && c.arguments.len() == 2 {
                        let target = prototype_owner(c.arguments[0].as_expression()?)?;
                        let src = own_property_descriptors_arg(c.arguments[1].as_expression()?)?;
                        return Some((target, vec![src], Vec::new()));
                    }
                    // Pattern C: `helper(Target, src1, ...)` or `obj.mixin(Target, src1, ...)`
                    if c.arguments.len() >= 2 {
                        let helper_nodes: Option<Vec<NodeId>> = match c.callee.without_parentheses() {
                            Expression::Identifier(id) => self
                                .sym_of(id)
                                .map(|s| self.a.aliased(s))
                                .and_then(|s| fn_helpers.get(&s).cloned()),
                            Expression::StaticMemberExpression(sm) => {
                                if let Expression::Identifier(obj_id) = sm.object.without_parentheses() {
                                    self.sym_of(obj_id)
                                        .map(|s| self.a.aliased(s))
                                        .and_then(|s| method_helpers.get(&(s, sm.property.name.to_string())).cloned())
                                } else {
                                    None
                                }
                            }
                            _ => None,
                        };
                        if let Some(copy_nodes) = helper_nodes {
                            let target = c.arguments[0].as_expression()?;
                            let mut srcs = Vec::new();
                            for arg in &c.arguments[1..] {
                                srcs.push(arg.as_expression()?);
                            }
                            return Some((target, srcs, copy_nodes));
                        }
                    }
                    None
                })() else {
                    continue;
                };

                let Some(target_class) = self.class_value(target_expr) else { continue };
                if !self.a.classes.contains_key(&target_class) {
                    continue;
                }
                let mut resolved_sources = Vec::new();
                let mut all_ok = true;
                for src in src_args {
                    if let Some(found) = self.resolve_mixin_object(src) {
                        resolved_sources.push(found);
                    } else {
                        all_ok = false;
                        break;
                    }
                }
                if all_ok && !resolved_sources.is_empty() {
                    sites.push(MixinSite {
                        call_node: c.node_id(),
                        helper_copy_calls,
                        target_class,
                        sources: resolved_sources,
                    });
                }
            }
        }

        // 3. Install each mixin's methods, getters, setters, and fields onto `target_class`.
        for site in sites {
            self.a.mixin_calls.insert(site.call_node);
            self.a.mixin_calls.extend(site.helper_copy_calls);
            let cname = site.target_class;
            for (src_file, var_name, obj) in site.sources {
                self.a.mixin_objects.insert(obj.node_id());
                let save_file = self.file;
                self.file = src_file;

                // Resolve `.d.ts` declared member types if the mixin const is typed there.
                let declared_members: HashMap<String, Ty> = var_name
                    .as_deref()
                    .and_then(|vn| self.var_typed_by(vn, false))
                    .and_then(|ty| ty.named_shape())
                    .and_then(|sh| self.a.shapes.get(sh as usize))
                    .map(|sh| sh.fields.iter().map(|f| (f.name.clone(), f.ty.clone())).collect())
                    .unwrap_or_default();

                let mut added_names: Vec<String> = Vec::new();
                let mut mixin_bodies: Vec<(&'a FunctionBody<'a>, bool)> = Vec::new();

                for prop in &obj.properties {
                    let ObjectPropertyKind::ObjectProperty(p) = prop else { continue };
                    if p.computed {
                        continue;
                    }
                    let Some(pname) = crate::infer::prop_name(&p.key) else { continue };
                    match p.kind {
                        PropertyKind::Get | PropertyKind::Set => {
                            let Expression::FunctionExpression(fe) = p.value.without_parentheses() else {
                                continue;
                            };
                            let Some(fbody) = &fe.body else { continue };
                            let is_get = p.kind == PropertyKind::Get;
                            let already = self.a.classes.get(&cname).is_some_and(|info| {
                                if is_get {
                                    info.getters.contains_key(&pname)
                                } else {
                                    info.setters.contains_key(&pname)
                                }
                            });
                            if already {
                                continue;
                            }
                            let decl_ty = declared_members.get(&pname).cloned();
                            let ll_name = format!(
                                "@ts.{cname}.{}{}",
                                if is_get { "get$" } else { "set$" },
                                crate::infer::symbolic(&pname)
                            );
                            let mut params = Vec::new();
                            let mut missing = Vec::new();
                            if !is_get {
                                for (i, item) in fe.params.items.iter().enumerate() {
                                    let pty = item
                                        .type_annotation
                                        .as_ref()
                                        .map(|a| self.resolve(&a.type_annotation))
                                        .or_else(|| (i == 0).then(|| decl_ty.clone()).flatten())
                                        .unwrap_or_else(|| {
                                            missing.push((i, item.span, false));
                                            super::PENDING
                                        });
                                    params.push(pty);
                                }
                            }
                            if !missing.is_empty() {
                                self.defer_method_params(ll_name.clone(), missing);
                            }
                            let ret = if is_get {
                                fe.return_type
                                    .as_ref()
                                    .map(|a| self.resolve(&a.type_annotation))
                                    .or(decl_ty)
                                    .unwrap_or_else(|| {
                                        self.pending_getters.push((
                                            cname.clone(),
                                            pname.clone(),
                                            src_file,
                                            fe.span,
                                        ));
                                        Ty::Error
                                    })
                            } else {
                                Ty::Void
                            };
                            let n = params.len();
                            let sig = FnSig {
                                function_kind: crate::ty::FunctionKind::NonConstructor,
                                reads_arguments: false,
                                min_args: n,
                                rest: false,
                                is_async: false,
                                is_generator: false,
                                yields: Ty::Void,
                                sent: Ty::Unknown,
                                ll_name,
                                params,
                                ret,
                                param_repr: vec![Repr::F64; n],
                                ret_repr: Repr::F64,
                                receiver: None,
                                properties: None,
                                predicate: None,
                            };
                            if let Some(info) = self.a.classes.get_mut(&cname) {
                                // An accessor installed by a mixin supersedes any placeholder field
                                // of the same name pulled from a companion `.d.ts` interface.
                                info.fields.retain(|f| f.name != pname);
                                if is_get {
                                    info.getters.insert(pname.clone(), sig);
                                } else {
                                    info.setters.insert(pname.clone(), sig);
                                }
                            }
                            self.a.class_mixins.entry(cname.clone()).or_default().push(MixinMember {
                                file: src_file,
                                name: pname.clone(),
                                kind: if is_get { MixinMemberKind::Get } else { MixinMemberKind::Set },
                                node: fe.node_id(),
                            });
                            added_names.push(pname);
                            mixin_bodies.push((fbody, false));
                        }
                        PropertyKind::Init => {
                            if let Expression::FunctionExpression(fe) = p.value.without_parentheses()
                                && let Some(fbody) = &fe.body
                            {
                                if self.a.classes.get(&cname).is_some_and(|info| info.methods.contains_key(&pname)) {
                                    continue;
                                }
                                let decl_fn = declared_members.get(&pname).and_then(|t| match t.inner() {
                                    Ty::Fn(f) => Some(std::sync::Arc::clone(f)),
                                    _ => None,
                                });
                                let mut params = Vec::new();
                                let mut missing = Vec::new();
                                for (i, item) in fe.params.items.iter().enumerate() {
                                    let pty = if let Some(ann) = &item.type_annotation {
                                        self.resolve(&ann.type_annotation)
                                    } else if let Some(df) = &decl_fn
                                        && let Some(t) = df.params.get(i)
                                    {
                                        t.clone()
                                    } else if let Some(init) = &item.initializer {
                                        let inferred = self.literal_default_ty(init).or_else(|| {
                                            let Expression::NewExpression(ne) = init.without_parentheses() else {
                                                return None;
                                            };
                                            let cname = self.class_value(&ne.callee)?;
                                            Some(Ty::Class(cname).opt_with(crate::ty::Nullish::UNDEF))
                                        });
                                        inferred.unwrap_or_else(|| {
                                            missing.push((i, item.span, false));
                                            super::PENDING
                                        })
                                    } else {
                                        missing.push((i, item.span, false));
                                        super::PENDING
                                    };
                                    params.push(pty);
                                }
                                let mut rest = fe.params.rest.is_some();
                                if let Some(rp) = &fe.params.rest {
                                    let i = params.len();
                                    let rty = if let Some(ann) = &rp.type_annotation {
                                        self.resolve(&ann.type_annotation)
                                    } else if let Some(df) = &decl_fn
                                        && df.rest
                                        && let Some(last) = df.params.last()
                                    {
                                        last.clone()
                                    } else {
                                        missing.push((i, rp.span, true));
                                        Ty::Array(std::sync::Arc::new(super::PENDING))
                                    };
                                    params.push(rty);
                                }
                                let reads_arguments = GenericSyntax::Fn(fe).reads_arguments();
                                rest = super::argument_tail(&mut params, rest, reads_arguments);
                                let ll_name = format!("@ts.{cname}.{}", crate::infer::symbolic(&pname));
                                if !missing.is_empty() {
                                    self.defer_method_params(ll_name.clone(), missing);
                                }
                                let param_repr = vec![Repr::F64; params.len()];
                                let ret = fe
                                    .return_type
                                    .as_ref()
                                    .map(|a| self.resolve(&a.type_annotation))
                                    .or_else(|| decl_fn.as_ref().map(|df| df.ret.clone()))
                                    .unwrap_or(Ty::Void);
                                let min_args = if let Some(df) = &decl_fn {
                                    df.min_args.min(fe.params.items.len())
                                } else {
                                    fe.params
                                        .items
                                        .iter()
                                        .take_while(|it| !it.optional && it.initializer.is_none())
                                        .count()
                                };
                                let sig = FnSig {
                                    params,
                                    min_args,
                                    rest,
                                    ret,
                                    yields: Ty::Void,
                                    sent: Ty::Unknown,
                                    param_repr,
                                    ret_repr: Repr::F64,
                                    is_async: fe.r#async,
                                    is_generator: fe.generator,
                                    receiver: None,
                                    reads_arguments,
                                    ll_name,
                                    function_kind: crate::ty::FunctionKind::NonConstructor,
                                    predicate: None,
                                    properties: None,
                                };
                                if let Some(info) = self.a.classes.get_mut(&cname) {
                                    info.fields.retain(|f| f.name != pname);
                                    info.methods.insert(pname.clone(), sig);
                                }
                                self.a.class_mixins.entry(cname.clone()).or_default().push(MixinMember {
                                    file: src_file,
                                    name: pname.clone(),
                                    kind: MixinMemberKind::Method,
                                    node: fe.node_id(),
                                });
                                added_names.push(pname);
                                mixin_bodies.push((fbody, false));
                            } else {
                                // Data property default on the mixin (e.g. `allowChildren: true`, `_maskEffect: null`).
                                let has_any = self.a.classes.get(&cname).is_some_and(|info| {
                                    info.fields.iter().any(|f| f.name == pname)
                                        || info.getters.contains_key(&pname)
                                        || info.setters.contains_key(&pname)
                                        || info.methods.contains_key(&pname)
                                });
                                if !has_any {
                                    let ty = declared_members
                                        .get(&pname)
                                        .cloned()
                                        .or_else(|| self.literal_default_ty(&p.value))
                                        .unwrap_or(Ty::Error);
                                    if let Some(info) = self.a.classes.get_mut(&cname) {
                                        info.fields.push(Field {
                                            optional: false,
                                            name: pname.clone(),
                                            ty,
                                            repr: Repr::Int,
                                        });
                                    }
                                    added_names.push(pname.clone());
                                }
                                // Only attach a mixin field initializer if the field lives on `cname`
                                // (and isn't a getter/setter/method).
                                if self.a.classes.get(&cname).is_some_and(|info| {
                                    info.fields.iter().any(|f| f.name == pname)
                                        && !info.getters.contains_key(&pname)
                                        && !info.setters.contains_key(&pname)
                                        && !info.methods.contains_key(&pname)
                                }) {
                                    self.a.class_mixins.entry(cname.clone()).or_default().push(MixinMember {
                                        file: src_file,
                                        name: pname,
                                        kind: MixinMemberKind::Field,
                                        node: p.node_id(),
                                    });
                                }
                            }
                        }
                    }
                }

                // Discover any `this.<field> = ...` assignments inside mixin methods/accessors
                // (e.g. `this._maskOptions = ...`) so those slots exist on `TargetClass`.
                if !mixin_bodies.is_empty() {
                    for (fname, _) in discover_js_fields_in_bodies(mixin_bodies) {
                        let has = self.a.classes.get(&cname).is_some_and(|info| {
                            info.fields.iter().any(|f| f.name == fname)
                                || info.getters.contains_key(&fname)
                                || info.setters.contains_key(&fname)
                                || info.methods.contains_key(&fname)
                        });
                        if !has {
                            if let Some(info) = self.a.classes.get_mut(&cname) {
                                info.fields.push(Field {
                                    optional: true,
                                    name: fname.clone(),
                                    ty: Ty::Error,
                                    repr: Repr::Int,
                                });
                            }
                            added_names.push(fname);
                        }
                    }
                }
                if !added_names.is_empty() {
                    self.a
                        .class_own_members
                        .entry(cname.clone())
                        .or_default()
                        .extend(added_names);
                }
                self.file = save_file;
            }
        }
    }

    /// Resolve a mixin source expression to `(file, optional_var_name, ObjectExpression)`.
    fn resolve_mixin_object(
        &self,
        expr: &'a Expression<'a>,
    ) -> Option<(FileId, Option<String>, &'a ObjectExpression<'a>)> {
        match expr.without_parentheses() {
            Expression::ObjectExpression(o) => Some((self.file, None, o)),
            Expression::TSAsExpression(a) => self.resolve_mixin_object(&a.expression),
            Expression::TSSatisfiesExpression(a) => self.resolve_mixin_object(&a.expression),
            Expression::Identifier(id) => {
                let sym = self.a.aliased(self.sym_of(id)?);
                let (file, _decl_node, _bind_node, init_node) = self.module_const(sym)?;
                let unit = self.graph.unit(file);
                let local = unit.local_node_id(init_node)?;
                let AstKind::ObjectExpression(o) = unit.semantic.nodes().kind(local) else {
                    return None;
                };
                // Recover the variable's declared name in `file` so `.d.ts` lookup matches it.
                let var_name = unit
                    .local_node_id(_bind_node)
                    .and_then(|l| match unit.semantic.nodes().kind(l) {
                        AstKind::BindingIdentifier(b) => Some(b.name.to_string()),
                        _ => None,
                    });
                Some((file, var_name, o))
            }
            _ => None,
        }
    }

    /// Simple literal type for an unannotated JS default value or mixin field.
    fn literal_default_ty(&self, expr: &Expression<'_>) -> Option<Ty> {
        match expr.without_parentheses() {
            Expression::NumericLiteral(_) => Some(Ty::Num),
            Expression::BooleanLiteral(_) => Some(Ty::Bool),
            Expression::StringLiteral(_) => Some(Ty::Str),
            Expression::UnaryExpression(u)
                if matches!(u.operator, UnaryOperator::UnaryNegation | UnaryOperator::UnaryPlus)
                    && matches!(u.argument.without_parentheses(), Expression::NumericLiteral(_)) =>
            {
                Some(Ty::Num)
            }
            _ => None,
        }
    }
}

/// `Object.assign(...)` with the global `Object`.
fn is_object_assign(c: &CallExpression<'_>) -> bool {
    let Expression::StaticMemberExpression(m) = c.callee.without_parentheses() else { return false };
    matches!(&m.object, Expression::Identifier(o) if o.name == "Object") && m.property.name == "assign"
}

/// `Object.defineProperties(...)` with the global `Object`.
fn is_object_define_properties(c: &CallExpression<'_>) -> bool {
    let Expression::StaticMemberExpression(m) = c.callee.without_parentheses() else { return false };
    matches!(&m.object, Expression::Identifier(o) if o.name == "Object")
        && m.property.name == "defineProperties"
}

/// Extract `X` from `X.prototype`.
fn prototype_owner<'a>(expr: &'a Expression<'a>) -> Option<&'a Expression<'a>> {
    let Expression::StaticMemberExpression(m) = expr.without_parentheses() else { return None };
    (m.property.name == "prototype").then_some(&m.object)
}

/// Extract `src` from `Object.getOwnPropertyDescriptors(src)`.
fn own_property_descriptors_arg<'a>(expr: &'a Expression<'a>) -> Option<&'a Expression<'a>> {
    let Expression::CallExpression(c) = expr.without_parentheses() else { return None };
    let Expression::StaticMemberExpression(m) = c.callee.without_parentheses() else { return None };
    if matches!(&m.object, Expression::Identifier(o) if o.name == "Object")
        && m.property.name == "getOwnPropertyDescriptors"
        && c.arguments.len() == 1
    {
        c.arguments[0].as_expression()
    } else {
        None
    }
}

/// Collect `Object.assign(Target.prototype, ...)` / `Object.defineProperties(Target.prototype, ...)`
/// call node ids inside `func(Target, ...)`. Non-empty iff `func` is a prototype mixin helper.
fn proto_mixin_copy_calls(func: &Function<'_>) -> Vec<NodeId> {
    use oxc_ast_visit::Visit;
    let Some(first) = func.params.items.first() else { return Vec::new() };
    let BindingPattern::BindingIdentifier(target_param) = &first.pattern else { return Vec::new() };
    let Some(body) = &func.body else { return Vec::new() };
    struct Checker<'b> {
        target: &'b str,
        calls: Vec<NodeId>,
    }
    impl<'a, 'b> Visit<'a> for Checker<'b> {
        fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
            if (is_object_assign(c) || is_object_define_properties(c))
                && let Some(first) = c.arguments.first().and_then(|a| a.as_expression())
                && let Some(Expression::Identifier(id)) = prototype_owner(first).map(|e| e.without_parentheses())
                && id.name.as_str() == self.target
            {
                self.calls.push(c.node_id());
                return;
            }
            oxc_ast_visit::walk::walk_call_expression(self, c);
        }
    }
    let mut checker = Checker { target: target_param.name.as_str(), calls: Vec::new() };
    checker.visit_function_body(body);
    checker.calls
}

fn single_return_expr<'a>(b: &'a FunctionBody<'a>) -> Option<&'a Expression<'a>> {
    let Statement::ReturnStatement(r) = b.statements.last()? else { return None };
    r.argument.as_ref()
}

fn arrow_return_expr<'a>(a: &'a ArrowFunctionExpression<'a>) -> Option<&'a Expression<'a>> {
    match &a.body {
        ArrowFunctionBody::FunctionBody(b) => single_return_expr(b),
        other => other.as_expression(),
    }
}

/// An accessor (`get`/`set`) defined via a property descriptor on a prototype
/// object (`Object.create(P, descriptors)` or `Object.defineProperty(..., k, { get })`).
#[derive(Clone)]
struct ProtoAccessor {
    file: FileId,
    name: String,
    getter: Option<NodeId>,
    setter: Option<NodeId>,
}

/// What the first pass found for the second to lay out.
#[derive(Default)]
pub(super) struct Plan {
    /// Prototype objects: the binding, the class of its slots, and where it
    /// is declared.
    protos: Vec<(SymbolId, String, FileId, NodeId, NodeId)>,
    /// Constructor functions: the file, the function's node, optional outer cast
    /// node, and its class.
    ctors: Vec<(FileId, NodeId, Option<NodeId>, String)>,
    /// Prototype descriptor accessors to type-check once bodies are walked.
    accessors: Vec<(String, ProtoAccessor)>,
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
struct CreatedWrites {
    made: NodeId,
    own: Vec<Write>,
    accessors: Vec<ProtoAccessor>,
    declarator: NodeId,
    explicit_target: Option<u32>,
}

struct Site {
    file: FileId,
    call: NodeId,
    /// The expression whose value the object is.
    made: NodeId,
    declarator: NodeId,
    explicit_target: Option<u32>,
    proto: String,
    own: Vec<Write>,
    accessors: Vec<ProtoAccessor>,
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
