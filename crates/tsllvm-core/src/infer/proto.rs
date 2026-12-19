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

type HelperProtoParent = (SymbolId, FileId, NodeId, NodeId, NodeId);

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
                match ctor.proto {
                    CtorProto::Sym(proto_sym) => {
                        if let Some((file, declarator, binding, init)) = self
                            .module_const(proto_sym)
                            .or_else(|| self.single_call_iife_const(proto_sym))
                        {
                            let proto = self.proto_class(proto_sym, file, declarator, binding, init);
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
                        } else if self.local_factory_proto_const(
                            proto_sym,
                            ctor.sym,
                            ctor.function,
                            ctor.write,
                        ) {
                            let class = self.unique(&ctor.name);
                            let mut info = blank_class(class.clone());
                            info.instance_proto = Some((0, Ty::Unknown));
                            info.hidden.insert(crate::infer::INSTANCE_PROTO_FIELD.to_string());
                            self.a.class_order.push(class.clone());
                            self.forget_members(&class);
                            self.a.classes.insert(class.clone(), info);
                            self.a.proto_ctors.insert(ctor.sym, (class.clone(), ctor.runs));
                            self.a.proto_ctor_proto_sym.insert(ctor.sym, proto_sym);
                            self.a.ctor_this.insert(ctor.function, class.clone());
                            self.a.prototype_writes.insert(ctor.write);
                            self.a.es5_skipped_writes.insert(ctor.write);
                            if let Some(init) = ctor.init {
                                self.a.ctor_inits.insert(init);
                            }
                            self.proto_plan.ctors.push((f, ctor.function, ctor.init, class));
                        }
                    }
                    CtorProto::InlineObj(obj_node) => {
                        let proto = self.proto_class_inline(&ctor.name, f, ctor.write, obj_node);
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
                }
            }
            for node in sem.nodes().iter() {
                let AstKind::VariableDeclarator(d) = node.kind() else { continue };
                let (BindingPattern::BindingIdentifier(id), Some(init)) = (&d.id, &d.init) else { continue };
                let Expression::CallExpression(call) = crate::infer::cast_inner(init) else { continue };
                let Some(local) = id.symbol_id.get() else { continue };
                let sym = self.global_sym(local);
                match self.class_iife(call) {
                    Some(IifeCtor::Pure(class)) => {
                        self.a.ctor_values.insert(sym, class.clone());
                        self.a.class_inits.insert(call.node_id(), class);
                    }
                    Some(IifeCtor::Runs { class, runs, ret_cast }) => {
                        self.a.proto_ctors.insert(sym, (class, runs));
                        if let Some(rc) = ret_cast {
                            self.a.ctor_inits.insert(rc);
                        }
                        let outer = init.without_parentheses().node_id();
                        if outer != call.node_id() {
                            self.a.ctor_inits.insert(outer);
                        }
                    }
                    None => {}
                }
            }
        }
    }

    /// `(function () { function F() {} F.prototype = P; return F })()`, or
    /// the same with an arrow or a `const F = function`: a call that defines
    /// one constructor function, sets its prototype and answers it. Returns
    /// `IifeCtor::Pure` when the IIFE has no other statements or `proto_objects`
    /// (so codegen may skip running it), and `IifeCtor::Runs` when the IIFE
    /// defines prototype objects or helpers that must execute at module load.
    fn class_iife(&self, call: &'a CallExpression<'a>) -> Option<IifeCtor> {
        if !call.arguments.is_empty() {
            return None;
        }
        let statements = match call.callee.without_parentheses() {
            Expression::FunctionExpression(f)
                if f.params.items.is_empty() && f.params.rest.is_none() && !f.r#async && !f.generator =>
            {
                &f.body.as_ref()?.statements
            }
            Expression::ArrowFunctionExpression(f)
                if f.params.items.is_empty() && f.params.rest.is_none() && !f.r#async =>
            {
                match &f.body {
                    ArrowFunctionBody::FunctionBody(b) => &b.statements,
                    _ => return None,
                }
            }
            _ => return None,
        };
        let (Statement::ReturnStatement(r), rest) = statements.split_last()? else { return None };
        let r_arg = r.argument.as_ref()?;
        let Expression::Identifier(answered) = crate::infer::cast_inner(r_arg) else { return None };
        let sym = self.sym_of(answered)?;
        let (class, runs) = self.a.proto_ctors.get(&sym)?;
        let runs = *runs;
        let only_it = rest.iter().all(|st| match st {
            Statement::FunctionDeclaration(f) => f.id.as_ref().is_some_and(|id| id.name == answered.name),
            Statement::VariableDeclaration(v) => v.declarations.iter().all(|d| {
                !self.a.proto_objects.contains_key(&d.node_id())
                    && matches!(&d.id, BindingPattern::BindingIdentifier(id) if id.name == answered.name)
            }),
            Statement::ExpressionStatement(e) => {
                let expr_id = e.expression.without_parentheses().node_id();
                self.a.prototype_writes.contains(&expr_id) && !self.a.proto_objects.contains_key(&expr_id)
            }
            _ => false,
        });
        if only_it {
            return Some(IifeCtor::Pure(class.clone()));
        }
        let unit = self.graph.unit(self.file);
        let call_local = unit.local_node_id(call.node_id())?;
        let nodes = unit.semantic.nodes();
        if nodes.ancestor_ids(call_local).any(|anc| {
            matches!(
                nodes.kind(anc),
                AstKind::Function(_)
                    | AstKind::ArrowFunctionExpression(_)
                    | AstKind::Class(_)
                    | AstKind::ForStatement(_)
                    | AstKind::ForInStatement(_)
                    | AstKind::ForOfStatement(_)
                    | AstKind::WhileStatement(_)
                    | AstKind::DoWhileStatement(_)
            )
        }) {
            return None;
        }
        let r_outer = r_arg.without_parentheses().node_id();
        let ret_cast = (r_outer != answered.node_id()).then_some(r_outer);
        Some(IifeCtor::Runs { class: class.clone(), runs, ret_cast })
    }

    pub(super) fn prototype_objects(&mut self) {
        // Every place an object is made out of a prototype, and the class
        // each prototype's slots are held in.
        let mut sites: Vec<Site> = Vec::new();
        let mut proto_this_targets: HashMap<String, Option<u32>> = HashMap::default();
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
                            if let Some((psym, pfile, pdecl, pbinding, pinit)) = self.helper_proto_info(proto_init.node_id()).0 {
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
                let Some((file, declarator, binding, init)) = self
                    .module_const(sym)
                    .or_else(|| self.single_call_iife_const(sym))
                else {
                    continue;
                };
                let proto = self.proto_class(sym, file, declarator, binding, init);
                let proto_target = if let Some(&cached) = proto_this_targets.get(&proto) {
                    cached
                } else {
                    let resolved = self.proto_this_target(file, init);
                    proto_this_targets.insert(proto.clone(), resolved);
                    resolved
                };
                let cw = self.created_writes(at, descriptors, proto_target);
                sites.push(Site {
                    file: f,
                    call: c.node_id(),
                    made: cw.made,
                    explicit_target: cw.explicit_target,
                    target: cw.target,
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
            let declared_ret: Option<Ty> = self.declared_ctor_ret(file, function, init);
            let mut absent = false;
            let mut fields = Vec::new();
            if self.a.classes[&class].instance_proto.is_some() {
                fields.push(Field {
                    optional: false,
                    name: crate::infer::INSTANCE_PROTO_FIELD.to_string(),
                    ty: Ty::Unknown,
                    repr: Repr::F64,
                });
            }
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
        self.specialize_prototype_factories();
        let mut protos = std::mem::take(&mut self.proto_plan.protos);
        // One class per prototype and set of own properties, which is what
        // an engine's hidden class is: the objects one factory makes share
        // a layout, and the slots are the prototype's.
        struct CreatedSite {
            file: FileId,
            explicit_target: Option<u32>,
            target: Option<u32>,
            class: String,
            proto: String,
        }
        struct CreatedLayout {
            proto: String,
            fields: Vec<Field>,
            explicit_target: Option<u32>,
            target: Option<u32>,
            class: String,
        }
        let mut layouts: Vec<CreatedLayout> = Vec::new();
        let mut made: HashMap<NodeId, String> = HashMap::default();
        let mut site_accessors: HashMap<String, Vec<ProtoAccessor>> = HashMap::default();
        let mut created_sites: Vec<CreatedSite> = Vec::new();
        for site in sites {
            self.file = site.file;
            // An object that is itself a prototype holds what it was given
            // and nothing writes it again, so its properties keep their
            // literals the way a `readonly` field does: a `_tag` there is
            // the discriminant every object made out of it reads.
            let prototype = protos.iter().any(|(.., init)| *init == site.made);
            let mut fields: Vec<Field> = Vec::new();
            let mut absent = false;
            for w in site.own {
                absent |= !w.always;
                let mut w_ty = w.ty;
                if !prototype
                    && let Some(tidx) = site.target
                    && let Some((_, tf)) = self.a.shapes.get(tidx as usize).and_then(|s| s.field(&w.name))
                    && let Some(adopted) = self.adopt_target_field_ty(&w_ty, w.lit.as_ref(), None, &tf.ty)
                {
                    w_ty = adopted;
                }
                let ty = match w.lit {
                    Some(lit) if prototype => lit,
                    _ if !prototype && matches!(w_ty, Ty::Undef | Ty::Null | Ty::Never) => Ty::Unknown,
                    _ => w_ty,
                };
                let ty = if w.always { ty } else { ty.opt() };
                fields.push(Field { optional: !w.always, name: w.name, ty, repr: Repr::F64 });
            }
            let same = |f: &[Field]| f.len() == fields.len()
                && f.iter().zip(&fields).all(|(a, b)| a.name == b.name && a.ty == b.ty && a.optional == b.optional);
            let class = match layouts.iter().find(|l| {
                site.accessors.is_empty()
                    && l.proto == site.proto
                    && l.explicit_target == site.explicit_target
                    && l.target == site.target
                    && same(&l.fields)
            }) {
                Some(l) => l.class.clone(),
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
                        layouts.push(CreatedLayout {
                            proto: site.proto.clone(),
                            fields,
                            explicit_target: site.explicit_target,
                            target: site.target,
                            class: class.clone(),
                        });
                    }
                    class
                }
            };
            if !prototype {
                created_sites.push(CreatedSite {
                    file: site.file,
                    explicit_target: site.explicit_target,
                    target: site.target,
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
                    let (helper_parent, helper_keys) = self.helper_proto_info(init);
                    if let Some((psym, pfile, pdecl, pbinding, pinit)) = helper_parent {
                        let parent_class = match protos.iter().find(|(s, ..)| *s == Some(psym)) {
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
                    for k in helper_keys {
                        if !slots.iter().any(|(n, _)| *n == k) {
                            slots.push((k, Ty::Unknown));
                        }
                    }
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
                                let parent_class = match protos.iter().find(|(s, ..)| *s == Some(psym)) {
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
            let reads_args = self.proto_object_reads_arguments(init, 0);
            let adjusted: Vec<(String, Ty)> = slots
                .into_iter()
                .map(|(name, ty)| {
                    let ty = match ty {
                        Ty::Fn(sig) => {
                            let mut sig = method_receiver(Arc::unwrap_or_clone(sig));
                            if reads_args.contains(&name) {
                                sig.rest = super::argument_tail(&mut sig.params, sig.rest, super::ArgumentsUse::Full);
                            }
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
        // annotations (e.g. `ContextImpl.baseHits`), seed missing optional data fields from
        // inferred target interfaces (e.g. `BigDecimal.normalized?`), widen existing narrow
        // fields from the target interface (e.g. `QueueProto.object.state` -> `Queue.State`),
        // and align `~effect/*` variance-object brand slots with
        // `readonly [TypeId]: "~effect/..."` target interfaces (e.g. `Logger`).
        for cs in created_sites {
            self.file = cs.file;
            if let Some((target_idx, optional_only)) = cs
                .explicit_target
                .map(|i| (i, false))
                .or_else(|| cs.target.map(|i| (i, true)))
                && let Some(tfields) = self.a.shapes.get(target_idx as usize).map(|s| s.fields.clone())
            {
                let mut seeded_optional = false;
                for tf in tfields {
                    if matches!(tf.ty.inner(), Ty::Fn(_))
                        || tf.name.starts_with('~')
                        || tf.name.starts_with("@@")
                    {
                        continue;
                    }
                    if optional_only
                        && ((!tf.optional && !tf.ty.is_opt())
                            || crate::infer::accessor_half(&tf.name).is_some())
                    {
                        continue;
                    }
                    if !self.class_or_proto_has_member(&cs.class, &tf.name)
                        && let Some(ci) = self.a.classes.get_mut(&cs.class)
                    {
                        seeded_optional |= optional_only;
                        let ty = if optional_only && tf.optional {
                            tf.ty.opt()
                        } else {
                            tf.ty
                        };
                        ci.fields.push(Field {
                            optional: optional_only || tf.optional,
                            name: tf.name,
                            ty,
                            repr: Repr::F64,
                        });
                    }
                }
                if seeded_optional {
                    self.a.observed_class_properties.insert(cs.class.clone());
                }
            }
            if let Some(target_idx) = cs.target
                && let Some(tshape) = self.a.shapes.get(target_idx as usize)
            {
                let updates: Vec<(usize, Ty)> = self
                    .a
                    .classes
                    .get(&cs.class)
                    .map(|ci| {
                        ci.fields
                            .iter()
                            .enumerate()
                            .filter_map(|(i, f)| {
                                if f.name.starts_with('~') || f.name.starts_with("@@") {
                                    return None;
                                }
                                let (_, tf) = tshape.field(&f.name)?;
                                let adopted = self.adopt_target_field_ty(&f.ty, None, None, &tf.ty)?;
                                let ty = if f.optional { adopted.opt() } else { adopted };
                                (ty != f.ty).then_some((i, ty))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                if let Some(ci) = self.a.classes.get_mut(&cs.class) {
                    for (i, ty) in updates {
                        ci.fields[i].ty = ty;
                    }
                }
            }
            self.align_proto_variance_brands(&cs.class, &cs.proto, cs.target);
        }
        self.align_factory_site_brands();
    }

    /// Whether `class` already carries `name` as an own field/member or inherits it
    /// along its `base` or `proto_parents` chain.
    fn class_or_proto_has_member(&self, class: &str, name: &str) -> bool {
        let Some(root) = self.a.classes.get(class) else {
            return false;
        };
        if root.field(name).is_some()
            || root.methods.contains_key(name)
            || root.getters.contains_key(name)
            || root.setters.contains_key(name)
            || root.proto.iter().any(|p| p.name == name)
        {
            return true;
        }
        let mut queue = std::collections::VecDeque::new();
        let mut seen: HashSet<&str> = HashSet::default();
        if let Some(base) = &root.base {
            queue.push_back((base.as_str(), true));
        }
        if let Some(parent) = self.a.proto_parents.get(class) {
            queue.push_back((parent.as_str(), false));
        }
        while let Some((k, check_fields)) = queue.pop_front() {
            if k == class || !seen.insert(k) {
                continue;
            }
            let Some(ci) = self.a.classes.get(k) else { continue };
            if (check_fields && ci.field(name).is_some())
                || ci.methods.contains_key(name)
                || ci.getters.contains_key(name)
                || ci.setters.contains_key(name)
                || ci.proto.iter().any(|p| p.name == name)
            {
                return true;
            }
            if let Some(base) = &ci.base {
                queue.push_back((base.as_str(), true));
            }
            if let Some(parent) = self.a.proto_parents.get(k) {
                queue.push_back((parent.as_str(), false));
            }
        }
        false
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
    /// Collect names of function properties on a prototype object literal (or
    /// spread base prototype constants) whose body reads `arguments`.
    /// `checked_properties` returns `tsc`'s declared 0-arg signature for those
    /// methods (e.g. `pipe() { return pipeArguments(this, arguments) }`), so
    /// without appending the synthetic rest tail (`argument_tail`) any witness
    /// call or proto-slot init drops all call arguments.
    fn proto_object_reads_arguments(&mut self, init: NodeId, depth: u8) -> HashSet<String> {
        let mut out: HashSet<String> = HashSet::default();
        if depth > 4 {
            return out;
        }
        let unit = self.graph.unit(self.file);
        let Some(local) = unit.local_node_id(init) else {
            return out;
        };
        let obj = match unit.semantic.nodes().kind(local) {
            AstKind::ObjectExpression(obj) => obj,
            AstKind::CallExpression(c) if is_object_define_properties(c) => {
                if let Some(Expression::ObjectExpression(o)) = c
                    .arguments
                    .first()
                    .and_then(|a| a.as_expression())
                    .map(|e| e.without_parentheses())
                {
                    o
                } else {
                    return out;
                }
            }
            _ => return out,
        };
        for prop in &obj.properties {
            match prop {
                ObjectPropertyKind::SpreadProperty(sp) => {
                    if let Expression::Identifier(id) = crate::infer::cast_inner(&sp.argument)
                        && let Some(sym) = self.sym_of(id)
                        && let Some((pfile, _, _, pinit)) = self
                            .module_const(self.a.aliased(sym))
                            .or_else(|| self.single_call_iife_const(self.a.aliased(sym)))
                    {
                        let save = self.file;
                        self.file = pfile;
                        let spread_reads = self.proto_object_reads_arguments(pinit, depth + 1);
                        self.file = save;
                        out.extend(spread_reads);
                    }
                }
                ObjectPropertyKind::ObjectProperty(p) if p.kind == PropertyKind::Init => {
                    let Some(name) = self.key_name(&p.key) else {
                        continue;
                    };
                    if let Expression::FunctionExpression(f) = crate::infer::cast_inner(&p.value)
                        && let Some(b) = &f.body
                        && !super::closure::params_bind_arguments(&f.params)
                        && LamBody::Block(b).arguments_use() == super::ArgumentsUse::Full
                    {
                        out.insert(name);
                    } else {
                        out.remove(&name);
                    }
                }
                _ => {}
            }
        }
        out
    }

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
                        && let Some((pfile, _, _, pinit)) = self
                            .module_const(self.a.aliased(sym))
                            .or_else(|| self.single_call_iife_const(self.a.aliased(sym)))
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
                arguments_length_only: false,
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
            self.invalidate_flattened(cname);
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
                arguments_length_only: false,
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
            self.invalidate_flattened(cname);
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
                me.enter_arguments(sig.arguments_use(), &sig.params, sig.rest, f.span);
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
    fn helper_proto_info(&mut self, init: NodeId) -> (Option<HelperProtoParent>, Vec<String>) {
        let saved = self.file;
        let mut parent = None;
        let mut keys = Vec::new();
        let unit = self.graph.unit(self.file);
        if let Some(local) = unit.local_node_id(init) {
            match unit.semantic.nodes().kind(local) {
                AstKind::CallExpression(call) => {
                    self.collect_helper_proto_call(call, 0, &mut parent, &mut keys);
                }
                AstKind::ObjectExpression(obj) => {
                    for prop in &obj.properties {
                        if let ObjectPropertyKind::SpreadProperty(sp) = prop
                            && let Expression::CallExpression(call) = crate::infer::cast_inner(&sp.argument)
                        {
                            self.collect_helper_proto_call(call, 0, &mut parent, &mut keys);
                        }
                    }
                }
                _ => {}
            }
        }
        self.file = saved;
        (parent, keys)
    }

    fn collect_helper_proto_call(
        &mut self,
        call: &'a CallExpression<'a>,
        depth: u8,
        parent: &mut Option<HelperProtoParent>,
        keys: &mut Vec<String>,
    ) {
        if depth >= 4 {
            return;
        }
        let Some((fn_file, ret_expr)) = (match call.callee.without_parentheses() {
            Expression::Identifier(id) => {
                if let Some(g) = self.generic_fns[self.file as usize].get(id.name.as_str()) {
                    let expr = match g.decl {
                        GenericSyntax::Fn(f) => f.body.as_deref().and_then(single_return_expr),
                        GenericSyntax::Arrow(a) => arrow_return_expr(a),
                        _ => None,
                    };
                    expr.map(|e| (g.file, e))
                } else {
                    self.sym_of(id)
                        .map(|s| self.a.aliased(s))
                        .and_then(|sym| self.resolve_fn_return_expr(sym))
                }
            }
            Expression::StaticMemberExpression(m) => {
                if let Expression::Identifier(ns) = m.object.without_parentheses()
                    && let Some(dep_file) = self.namespace_file(ns)
                    && let Some(export) = self.exports[dep_file as usize].get(m.property.name.as_str())
                {
                    if let Some(g) = &export.generic_fn {
                        let expr = match g.decl {
                            GenericSyntax::Fn(f) => f.body.as_deref().and_then(single_return_expr),
                            GenericSyntax::Arrow(a) => arrow_return_expr(a),
                            _ => None,
                        };
                        expr.map(|e| (g.file, e))
                    } else {
                        export
                            .var
                            .map(|s| self.a.aliased(s))
                            .and_then(|sym| self.resolve_fn_return_expr(sym))
                    }
                } else {
                    None
                }
            }
            _ => None,
        }) else {
            return;
        };
        let prev_file = self.file;
        self.file = fn_file;
        let inner = crate::infer::cast_inner(ret_expr);
        let spread_id = match inner {
            Expression::ObjectExpression(o) => {
                for p in &o.properties {
                    if let ObjectPropertyKind::ObjectProperty(pr) = p
                        && let Some(k) = self.key_name(&pr.key)
                        && !keys.contains(&k)
                    {
                        keys.push(k);
                    }
                }
                let direct_spread = o.properties.iter().find_map(|p| {
                    let ObjectPropertyKind::SpreadProperty(sp) = p else { return None };
                    match crate::infer::cast_inner(&sp.argument) {
                        Expression::Identifier(id) => Some(id.as_ref()),
                        _ => None,
                    }
                });
                if direct_spread.is_none() {
                    for p in &o.properties {
                        if let ObjectPropertyKind::SpreadProperty(sp) = p
                            && let Expression::CallExpression(nested) = crate::infer::cast_inner(&sp.argument)
                        {
                            self.collect_helper_proto_call(nested, depth + 1, parent, keys);
                        }
                    }
                }
                direct_spread
            }
            Expression::CallExpression(c) => {
                if let Some((p, _)) = create_argument(c) {
                    Some(p)
                } else if is_object_assign(c)
                    && let Some(first) = c.arguments.first().and_then(|a| a.as_expression())
                    && let Expression::CallExpression(inner_c) = first.without_parentheses()
                    && let Some((p, _)) = create_argument(inner_c)
                {
                    Some(p)
                } else {
                    self.collect_helper_proto_call(c, depth + 1, parent, keys);
                    None
                }
            }
            _ => None,
        };
        if parent.is_none()
            && let Some(spread_id) = spread_id
            && let Some(ref_id) = spread_id.reference_id.get()
        {
            let fn_unit = self.graph.unit(fn_file);
            if let Some(local_sym) = fn_unit.semantic.scoping().get_reference(ref_id).symbol_id() {
                let spread_sym = self.a.aliased(SymbolId::from_usize(fn_unit.sym_base + local_sym.index()));
                if let Some((pfile, pdecl, pbinding, pinit)) = self.module_const(spread_sym) {
                    *parent = Some((spread_sym, pfile, pdecl, pbinding, pinit));
                }
            }
        }
        self.file = prev_file;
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
        if let Some((_, class, ..)) = self.proto_plan.protos.iter().find(|(s, ..)| *s == Some(sym)) {
            return class.clone();
        }
        let class = self.unique(&format!("{}.prototype", self.graph.symbol_name(sym)));
        self.a.proto_objects.insert(declarator, class.clone());
        // Registered now so a class may name it before its slots are read.
        self.a.class_order.push(class.clone());
        self.forget_members(&class);
        self.a.classes.insert(class.clone(), blank_class(class.clone()));
        self.proto_plan.protos.push((Some(sym), class.clone(), file, binding, init));
        class
    }

    /// A prototype class for an inline object-literal assignment
    /// (`Stream.prototype = { ... }`) at module top level or inside a
    /// single-call module IIFE.
    fn proto_class_inline(
        &mut self,
        name: &str,
        file: FileId,
        write_node: NodeId,
        obj_node: NodeId,
    ) -> String {
        let class = self.unique(&format!("{name}.prototype"));
        self.a.proto_objects.insert(write_node, class.clone());
        self.a.class_order.push(class.clone());
        self.forget_members(&class);
        self.a.classes.insert(class.clone(), blank_class(class.clone()));
        self.proto_plan.protos.push((None, class.clone(), file, obj_node, obj_node));
        class
    }

    /// Resolve a constructor's declared instance return type from its outer
    /// cast node (`init`), or from the enclosing `VariableDeclarator`'s
    /// explicit type annotation when `init` is `as any`.
    fn declared_ctor_ret(&mut self, file: FileId, function: NodeId, init: Option<NodeId>) -> Option<Ty> {
        if let Some(init_node) = init
            && let Some(local) = self.graph.unit(file).local_node_id(init_node)
        {
            let span = self.graph.unit(file).semantic.nodes().kind(local).span();
            if let Some(ty) = self.checked_lowered(init_node, span)
                && let Ty::Fn(sig) = ty.inner()
                && sig.construct
            {
                return Some(sig.ret.clone());
            }
        }
        let local_fn = self.graph.unit(file).local_node_id(function)?;
        let nodes = self.graph.unit(file).semantic.nodes();
        let mut declarator = None;
        for anc in nodes.ancestor_ids(local_fn) {
            match nodes.kind(anc) {
                AstKind::ParenthesizedExpression(_)
                | AstKind::TSAsExpression(_)
                | AstKind::TSSatisfiesExpression(_)
                | AstKind::TSNonNullExpression(_) => continue,
                AstKind::VariableDeclarator(d) => {
                    declarator = Some(d);
                    break;
                }
                _ => break,
            }
        }
        let d = declarator?;
        let ann = d.type_annotation.as_ref()?;
        if let BindingPattern::BindingIdentifier(id) = &d.id
            && let Some(ty) = self.checked_lowered(id.node_id(), id.span)
            && let Ty::Fn(sig) = ty.inner()
            && sig.construct
        {
            return Some(sig.ret.clone());
        }
        let mark = self.error_mark();
        let quiet = std::mem::replace(&mut self.quiet, true);
        let ty = self.resolve(&ann.type_annotation);
        if self.error_mark() != mark {
            self.rollback_errors(mark);
        }
        self.quiet = quiet;
        match ty.inner() {
            Ty::Fn(sig) if sig.construct => Some(sig.ret.clone()),
            _ => None,
        }
    }

    /// `F.prototype = P` with `F` a function this file binds and `P` a name
    /// or an inline object literal at module top level / single-call IIFE:
    /// a function expression a `const` holds, however it is cast, or a
    /// declared function with nothing in its body.
    fn prototype_write(&self, a: &'a AssignmentExpression<'a>) -> Option<Ctor> {
        if a.operator != AssignmentOperator::Assign {
            return None;
        }
        let AssignmentTarget::StaticMemberExpression(m) = &a.left else { return None };
        let Expression::Identifier(f) = &m.object else { return None };
        if m.property.name != "prototype" {
            return None;
        }
        let sem = self.sem();
        let proto = match crate::infer::cast_inner(&a.right) {
            Expression::Identifier(p) => CtorProto::Sym(self.sym_of(p)?),
            Expression::ObjectExpression(o) => {
                let a_local = self.graph.unit(self.file).local_node_id(a.node_id())?;
                if !is_top_level_or_single_call_iife(sem.nodes(), a_local) {
                    return None;
                }
                CtorProto::InlineObj(o.node_id())
            }
            _ => return None,
        };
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
            proto,
        })
    }

    /// A `const` declared directly inside a 0-param, 0-arg single-call module
    /// IIFE with no enclosing function, arrow, class, or loop up to `Program`.
    fn single_call_iife_const(&self, sym: SymbolId) -> Option<(FileId, NodeId, NodeId, NodeId)> {
        let i = sym.index();
        let (file, unit) = self.graph.units.iter().enumerate().rev().find(|(_, u)| i >= u.sym_base)?;
        let local = SymbolId::from_usize(i - unit.sym_base);
        let scoping = unit.semantic.scoping();
        if local.index() >= scoping.symbols_len() {
            return None;
        }
        let nodes = unit.semantic.nodes();
        let declared = scoping.symbol_declaration(local);
        let AstKind::VariableDeclarator(d) = nodes.kind(declared) else { return None };
        let AstKind::VariableDeclaration(v) = nodes.parent_kind(declared) else { return None };
        if v.kind != VariableDeclarationKind::Const {
            return None;
        }
        let decl_node = nodes.parent_id(declared);
        let body_node = nodes.parent_id(decl_node);
        if !matches!(nodes.kind(body_node), AstKind::FunctionBody(_)) {
            return None;
        }
        let fn_node = nodes.parent_id(body_node);
        if !is_single_call_module_iife(nodes, fn_node) {
            return None;
        }
        let BindingPattern::BindingIdentifier(id) = &d.id else { return None };
        let init = crate::infer::cast_inner(d.init.as_ref()?);
        Some((file as FileId, d.node_id(), id.node_id(), init.node_id()))
    }

    /// Multi-call factory constructor check: `const Proto = ...; const F = function...;
    /// F.prototype = Proto;` inside the same enclosing function `E`, where `F`
    /// never escapes `E` except as the direct callee of `new F(...)` and `F`
    /// has no valued `return` statement.
    fn local_factory_proto_const(
        &self,
        proto_sym: SymbolId,
        ctor_sym: SymbolId,
        ctor_fn: NodeId,
        write_node: NodeId,
    ) -> bool {
        let unit = self.graph.unit(self.file);
        let proto_owner = self.graph.units.iter().enumerate().rev().find(|(_, u)| proto_sym.index() >= u.sym_base);
        if proto_owner.is_none_or(|(f, _)| f as FileId != self.file) {
            return false;
        }
        let ctor_owner = self.graph.units.iter().enumerate().rev().find(|(_, u)| ctor_sym.index() >= u.sym_base);
        if ctor_owner.is_none_or(|(f, _)| f as FileId != self.file) {
            return false;
        }
        let proto_local = SymbolId::from_usize(proto_sym.index() - unit.sym_base);
        let ctor_local = SymbolId::from_usize(ctor_sym.index() - unit.sym_base);
        let scoping = unit.semantic.scoping();
        if proto_local.index() >= scoping.symbols_len() || ctor_local.index() >= scoping.symbols_len() {
            return false;
        }
        let nodes = unit.semantic.nodes();
        let proto_decl = scoping.symbol_declaration(proto_local);
        let AstKind::VariableDeclarator(proto_d) = nodes.kind(proto_decl) else { return false };
        if proto_d.init.is_none() {
            return false;
        }
        let AstKind::VariableDeclaration(proto_v) = nodes.parent_kind(proto_decl) else { return false };
        if proto_v.kind != VariableDeclarationKind::Const {
            return false;
        }
        let proto_v_node = nodes.parent_id(proto_decl);
        let body_node = nodes.parent_id(proto_v_node);
        if !matches!(nodes.kind(body_node), AstKind::FunctionBody(_)) {
            return false;
        }
        let enclosing_fn = nodes.parent_id(body_node);
        if !matches!(
            nodes.kind(enclosing_fn),
            AstKind::Function(_) | AstKind::ArrowFunctionExpression(_)
        ) {
            return false;
        }
        // `ctor_sym` and `write_node` must belong to the same enclosing function `E`
        // and not sit inside a loop or nested function inside `E`.
        let ctor_decl = scoping.symbol_declaration(ctor_local);
        let Some(write_local) = unit.local_node_id(write_node) else { return false };
        let same_top_fn = |start: NodeId| -> bool {
            for anc in nodes.ancestor_ids(start) {
                if anc == enclosing_fn {
                    return true;
                }
                match nodes.kind(anc) {
                    AstKind::Function(_)
                    | AstKind::ArrowFunctionExpression(_)
                    | AstKind::Class(_)
                    | AstKind::ForStatement(_)
                    | AstKind::ForInStatement(_)
                    | AstKind::ForOfStatement(_)
                    | AstKind::WhileStatement(_)
                    | AstKind::DoWhileStatement(_) => return false,
                    _ => {}
                }
            }
            false
        };
        if !same_top_fn(ctor_decl) || !same_top_fn(write_local) {
            return false;
        }
        // Escape check: every reference to `ctor_sym` must be either the LHS
        // object of `write_node` or the direct callee of a `NewExpression`
        // inside `E` (including closures nested inside `E`).
        let AstKind::AssignmentExpression(write_assign) = nodes.kind(write_local) else { return false };
        let write_lhs_ref = match &write_assign.left {
            AssignmentTarget::StaticMemberExpression(m) => match m.object.without_parentheses() {
                Expression::Identifier(id) => id.reference_id.get(),
                _ => None,
            },
            _ => None,
        };
        let Some(write_lhs_ref) = write_lhs_ref else { return false };
        for &ref_id in scoping.get_resolved_reference_ids(ctor_local) {
            if ref_id == write_lhs_ref {
                continue;
            }
            let ref_node = scoping.get_reference(ref_id).node_id();
            if !nodes.ancestor_ids(ref_node).any(|anc| anc == enclosing_fn) {
                return false;
            }
            let mut is_new_callee = false;
            for anc in nodes.ancestor_ids(ref_node) {
                match nodes.kind(anc) {
                    AstKind::ParenthesizedExpression(_) => continue,
                    AstKind::NewExpression(ne) => {
                        if let Expression::Identifier(id) = ne.callee.without_parentheses()
                            && id.reference_id.get() == Some(ref_id)
                        {
                            is_new_callee = true;
                        }
                        break;
                    }
                    _ => break,
                }
            }
            if !is_new_callee {
                return false;
            }
        }
        // Constructor body must have no `ReturnStatement` with `argument.is_some()`.
        let Some(ctor_fn_local) = unit.local_node_id(ctor_fn) else { return false };
        let AstKind::Function(f) = nodes.kind(ctor_fn_local) else { return false };
        if let Some(body) = &f.body
            && fn_body_has_valued_return(body)
        {
            return false;
        }
        true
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
        proto_target: Option<u32>,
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
        let explicit_target = self.enclosing_target_shape_direct(declarator, true);
        let target = explicit_target
            .or_else(|| self.enclosing_target_shape_direct(declarator, false))
            .or(proto_target)
            .or_else(|| self.enclosing_wrapper_target_shape(declarator));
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
                let inner_rhs = crate::infer::cast_inner(&a.right);
                let bare_map_or_set = match inner_rhs {
                    Expression::NewExpression(ne) if ne.type_arguments.is_none() => {
                        match ne.callee.without_parentheses() {
                            Expression::Identifier(id) if id.name == "Map" => Some(true),
                            Expression::Identifier(id) if id.name == "Set" => Some(false),
                            _ => None,
                        }
                    }
                    _ => None,
                };
                let bare_empty_arr = matches!(inner_rhs, Expression::ArrayExpression(arr) if arr.elements.is_empty());
                let mut ty = self.checked_lowered(a.right.node_id(), a.right.span());
                let lit = self.checked_literal(a.right.node_id(), a.right.span()).or_else(|| match inner_rhs {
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
                if let Some(tidx) = target
                    && let Some((_, tf)) = self.a.shapes.get(tidx as usize).and_then(|s| s.field(&name))
                {
                    match &ty {
                        None => {
                            let matches_container = matches!(
                                (bare_map_or_set, tf.ty.inner()),
                                (Some(true), Ty::Map(..)) | (Some(false), Ty::Set(_))
                            ) || (bare_empty_arr
                                && matches!(tf.ty.peel_opt(), Ty::Array(te)
                                    if !matches!(te.peel_opt(), Ty::Any | Ty::Unknown | Ty::Never | Ty::Error | Ty::Void)));
                            if matches_container {
                                ty = Some(tf.ty.clone());
                            } else if let Ty::Union(u) = tf.ty.peel_opt()
                                && let Expression::ObjectExpression(obj) = inner_rhs
                                && let Some(info) = self.a.unions.get(*u as usize)
                                && let Some(tag_val) = object_literal_union_tag(obj, &info.tag, info.numeric)
                                && matches!(info.member_of(&tag_val), Some(crate::mir::FieldOwner::Shape(_)))
                            {
                                ty = Some(tf.ty.clone());
                            }
                        }
                        Some(cur) => {
                            if let Some(adopted) = self.adopt_target_field_ty(cur, lit.as_ref(), Some(&a.right), &tf.ty) {
                                ty = Some(adopted);
                            }
                        }
                    }
                }
                let Some(ty) = ty else { continue };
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
        CreatedWrites { made: made.1, own: once, accessors, explicit_target, target }
    }

    /// Resolve a prototype's target interface from its own `this: Target`
    /// method or getter parameter annotations (e.g. `QueueProto.toJSON(this: Queue<...>)`).
    fn proto_this_target(&mut self, proto_file: FileId, proto_init: NodeId) -> Option<u32> {
        let fns = {
            let unit = self.graph.unit(proto_file);
            let local = unit.local_node_id(proto_init)?;
            let mut out: Vec<&'a Function<'a>> = Vec::new();
            match unit.semantic.nodes().kind(local) {
                AstKind::ObjectExpression(obj) => collect_proto_this_fns_obj(obj, &mut out),
                AstKind::CallExpression(c) => collect_proto_this_fns_call(c, &mut out),
                _ => {}
            }
            out
        };
        if fns.is_empty() {
            return None;
        }
        let save_file = self.file;
        self.file = proto_file;
        let mut best: Option<(u32, usize)> = None;
        for f in fns {
            let Some(ann) = f
                .this_param
                .as_deref()
                .and_then(|tp| tp.type_annotation.as_ref())
                .map(|a| &a.type_annotation)
            else {
                continue;
            };
            if let Some(sid) = self.resolve_target_ann(ann, f.type_parameters.as_deref(), false)
                && let Some(shape) = self.a.shapes.get(sid as usize)
                && !shape.fields.is_empty()
            {
                let count = shape.fields.len();
                if best.is_none_or(|(_, prev)| count > prev) {
                    best = Some((sid, count));
                }
            }
        }
        self.file = save_file;
        best.map(|(sid, _)| sid)
    }

    /// Decide whether a written field on an `Object.create(P)` class should adopt
    /// `target_ty` from the site's target interface shape.
    fn adopt_target_field_ty(
        &self,
        written: &Ty,
        lit: Option<&Ty>,
        rhs: Option<&'a Expression<'a>>,
        target_ty: &Ty,
    ) -> Option<Ty> {
        if written == target_ty {
            return None;
        }
        if matches!(target_ty.peel_opt(), Ty::Unknown | Ty::Any | Ty::Error | Ty::Never | Ty::Void) {
            return None;
        }
        if let Some(wn) = written.nullish()
            && !target_ty.nullish().is_some_and(|tn| tn.covers(wn))
        {
            return None;
        }
        if matches!(written, Ty::Undef | Ty::Null | Ty::Never) {
            return Some(target_ty.clone());
        }
        if matches!(written.peel_opt(), Ty::Fn(_)) && matches!(target_ty.peel_opt(), Ty::Fn(_)) {
            return None;
        }
        if matches!(written.peel_opt(), Ty::Class(_))
            && matches!(target_ty.peel_opt(), Ty::Iface(_) | Ty::Shape(_))
        {
            return None;
        }
        let type_level_ok = |g: &Ty, w: &Ty| {
            let mut rel = self.type_relation();
            rel.type_level = true;
            rel.no_views = true;
            rel.compatible_strict_any(g, w)
        };
        let shape_keys_match = |wshape: &Shape, tshape: &Shape| -> bool {
            !tshape.fields.is_empty()
                && tshape
                    .fields
                    .iter()
                    .all(|tf| tf.optional || tf.name.starts_with("@@") || wshape.field(&tf.name).is_some())
                && wshape
                    .fields
                    .iter()
                    .all(|wf| wf.name.starts_with("@@") || tshape.field(&wf.name).is_some())
        };
        if let Ty::Union(u) = target_ty.peel_opt() {
            let info = self.a.unions.get(*u as usize)?;
            if let Some(Expression::ObjectExpression(obj)) = rhs.map(crate::infer::cast_inner)
                && let Some(tag_val) = object_literal_union_tag(obj, &info.tag, info.numeric)
                && let Some(crate::mir::FieldOwner::Shape(arm_sid)) = info.member_of(&tag_val)
                && let Some(ashape) = self.a.shapes.get(arm_sid as usize)
            {
                let has_spread = obj
                    .properties
                    .iter()
                    .any(|p| matches!(p, ObjectPropertyKind::SpreadProperty(_)));
                let wshape = match written.peel_opt() {
                    Ty::Shape(ws) => self.a.shapes.get(*ws as usize),
                    _ => None,
                };
                let covers_arm = ashape.fields.iter().all(|af| {
                    af.optional
                        || af.name.starts_with("@@")
                        || obj.properties.iter().any(|p| {
                            matches!(
                                p,
                                ObjectPropertyKind::ObjectProperty(pr)
                                    if pr.key.static_name().as_deref() == Some(af.name.as_str())
                            )
                        })
                        || wshape.is_some_and(|ws| ws.field(&af.name).is_some())
                        || has_spread
                });
                if covers_arm {
                    return Some(target_ty.clone());
                }
            }
            if type_level_ok(written, target_ty) {
                return Some(target_ty.clone());
            }
            if let Ty::Shape(ws) = written.peel_opt()
                && let Some(wshape) = self.a.shapes.get(*ws as usize)
                && let Some((_, wtag)) = wshape.field(&info.tag)
            {
                let matches_arm = info.members.iter().any(|(arm_tag, owner)| {
                    let crate::mir::FieldOwner::Shape(arm_s) = owner else { return false };
                    let tag_ok = if !info.numeric {
                        matches!(wtag.ty.peel_opt(), Ty::Str)
                            || matches!(wtag.ty.peel_opt(), Ty::StrLit(s) if s == arm_tag)
                    } else {
                        matches!(wtag.ty.peel_opt(), Ty::Num)
                            || matches!(wtag.ty.peel_opt(), Ty::NumSet(ns) if ns.len() == 1 && ns[0].to_string() == *arm_tag)
                    };
                    tag_ok
                        && self
                            .a
                            .shapes
                            .get(*arm_s as usize)
                            .is_some_and(|ashape| shape_keys_match(wshape, ashape))
                });
                if matches_arm {
                    return Some(target_ty.clone());
                }
            }
            return None;
        }
        if let Ty::Sum(s) = target_ty.peel_opt() {
            if self.a.cell_sum == Some(*s) {
                return None;
            }
            if type_level_ok(written, target_ty) {
                return Some(target_ty.clone());
            }
            if let Ty::Shape(ws) = written.peel_opt()
                && let Some(wshape) = self.a.shapes.get(*ws as usize)
                && let Some(sinfo) = self.a.sums.get(*s as usize)
                && sinfo.members.iter().any(|m| {
                    matches!(m.peel_opt(), Ty::Shape(arm_s) | Ty::Iface(arm_s)
                        if self.a.shapes.get(*arm_s as usize).is_some_and(|ashape| shape_keys_match(wshape, ashape)))
                })
            {
                return Some(target_ty.clone());
            }
            return None;
        }
        if matches!(
            target_ty.peel_opt(),
            Ty::StrLit(_) | Ty::StrSet(_) | Ty::NumSet(_) | Ty::BoolLit(_)
        ) && (written.is_opt() == target_ty.is_opt() || !target_ty.is_opt())
        {
            if type_level_ok(written, target_ty) {
                return Some(target_ty.clone());
            }
            if let Some(l) = lit
                && type_level_ok(l, target_ty)
            {
                return Some(target_ty.clone());
            }
            return None;
        }
        if let Some(rhs_expr) = rhs {
            let inner_rhs = crate::infer::cast_inner(rhs_expr);
            let is_bare_map = matches!(
                inner_rhs,
                Expression::NewExpression(ne)
                    if ne.type_arguments.is_none()
                        && matches!(ne.callee.without_parentheses(), Expression::Identifier(id) if id.name == "Map")
            );
            let is_bare_set = matches!(
                inner_rhs,
                Expression::NewExpression(ne)
                    if ne.type_arguments.is_none()
                        && matches!(ne.callee.without_parentheses(), Expression::Identifier(id) if id.name == "Set")
            );
            let is_empty_arr = matches!(inner_rhs, Expression::ArrayExpression(arr) if arr.elements.is_empty());
            match (written.peel_opt(), target_ty.peel_opt()) {
                (Ty::Map(wk, wv), Ty::Map(tk, tv))
                    if is_bare_map
                        && matches!(wk.peel_opt(), Ty::Any | Ty::Unknown | Ty::Never)
                        && matches!(wv.peel_opt(), Ty::Any | Ty::Unknown | Ty::Never)
                        && !(matches!(tk.peel_opt(), Ty::Any | Ty::Unknown | Ty::Never)
                            && matches!(tv.peel_opt(), Ty::Any | Ty::Unknown | Ty::Never)) =>
                {
                    return Some(target_ty.clone());
                }
                (Ty::Set(we), Ty::Set(te))
                    if is_bare_set
                        && matches!(we.peel_opt(), Ty::Any | Ty::Unknown | Ty::Never)
                        && !matches!(te.peel_opt(), Ty::Any | Ty::Unknown | Ty::Never | Ty::Error | Ty::Void) =>
                {
                    return Some(target_ty.clone());
                }
                (Ty::Array(we), Ty::Array(te))
                    if is_empty_arr
                        && matches!(we.peel_opt(), Ty::Any | Ty::Unknown | Ty::Never)
                        && !matches!(te.peel_opt(), Ty::Any | Ty::Unknown | Ty::Never | Ty::Error | Ty::Void) =>
                {
                    return Some(target_ty.clone());
                }
                _ => {}
            }
        }
        None
    }

    fn resolve_target_ann(
        &mut self,
        ann: &'a TSType<'a>,
        tps: Option<&'a TSTypeParameterDeclaration<'a>>,
        unwrap_promise: bool,
    ) -> Option<u32> {
        let scope = tps.map(|ps| self.own_type_params(ps));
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
        if unwrap_promise && let Ty::Promise(inner) = ty.inner() {
            return inner.named_shape();
        }
        ty.named_shape().or_else(|| match ty.inner() {
            Ty::Fn(sig) if sig.construct => sig.ret.named_shape(),
            _ => None,
        })
    }

    /// Resolve the declared target shape of an `Object.create(P)` declarator.
    ///
    /// Reads the explicit type annotation (`const self: Target = Object.create(P)`)
    /// or, when `!explicit_only`, the enclosing function's return type annotation
    /// (including `Promise<Target>` and single-result wrappers such as `Effect<Target, ...>`).
    pub(super) fn enclosing_target_shape(&mut self, declarator: NodeId, explicit_only: bool) -> Option<u32> {
        self.enclosing_target_shape_direct(declarator, explicit_only)
            .or_else(|| (!explicit_only).then(|| self.enclosing_wrapper_target_shape(declarator)).flatten())
    }

    fn enclosing_target_shape_direct(&mut self, declarator: NodeId, explicit_only: bool) -> Option<u32> {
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
        self.resolve_target_ann(ann, enclosing_tps, !explicit_only)
    }

    /// Resolve a target shape from an enclosing single-result wrapper factory.
    ///
    /// Handles `Effect<Target, ...>` and `Promise<Target>` when `declarator` sits
    /// inside an unannotated callback passed to a call (e.g. `withFiber`, `Effect.map`).
    fn enclosing_wrapper_target_shape(&mut self, declarator: NodeId) -> Option<u32> {
        let nodes = self.sem().nodes();
        let mut cursor = declarator;
        let mut saw_inner_fn = false;
        let (outer_tps, outer_ret) = loop {
            let mut next_fn = None;
            for anc in nodes.ancestor_ids(cursor) {
                match nodes.kind(anc) {
                    AstKind::ArrowFunctionExpression(f) => {
                        next_fn = Some((
                            anc,
                            f.type_parameters.as_deref(),
                            f.return_type.as_ref().map(|a| &a.type_annotation),
                        ));
                        break;
                    }
                    AstKind::Function(f) => {
                        next_fn = Some((
                            anc,
                            f.type_parameters.as_deref(),
                            f.return_type.as_ref().map(|a| &a.type_annotation),
                        ));
                        break;
                    }
                    AstKind::Class(_) => return None,
                    _ => {}
                }
            }
            let (fn_anc, tps, ret) = next_fn?;
            if let Some(ret_ann) = ret {
                if !saw_inner_fn {
                    return None;
                }
                break (tps, ret_ann);
            }
            let fn_node_id = nodes.kind(fn_anc).node_id();
            let mut call_anc: Option<NodeId> = None;
            for anc in nodes.ancestor_ids(fn_anc) {
                match nodes.kind(anc) {
                    AstKind::ParenthesizedExpression(_)
                    | AstKind::TSAsExpression(_)
                    | AstKind::TSSatisfiesExpression(_)
                    | AstKind::TSNonNullExpression(_) => continue,
                    AstKind::CallExpression(c) if c.callee.without_parentheses().node_id() != fn_node_id => {
                        call_anc = Some(anc);
                        break;
                    }
                    _ => break,
                }
            }
            cursor = call_anc?;
            saw_inner_fn = true;
        };
        let wrapped = unwrap_single_result_wrapper_ann(outer_ret)?;
        self.resolve_target_ann(wrapped, outer_tps, false)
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
                let args_use = GenericSyntax::Fn(f).arguments_use();
                rest = super::argument_tail(&mut params, rest, args_use);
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
                        reads_arguments: args_use != super::ArgumentsUse::None,
                        arguments_length_only: args_use == super::ArgumentsUse::LengthOnly,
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
                                arguments_length_only: false,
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
                                let args_use = GenericSyntax::Fn(fe).arguments_use();
                                rest = super::argument_tail(&mut params, rest, args_use);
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
                                    reads_arguments: args_use != super::ArgumentsUse::None,
                                    arguments_length_only: args_use == super::ArgumentsUse::LengthOnly,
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
                    self.invalidate_flattened(&cname);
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
    /// Prototype objects: optional binding symbol (`None` for inline
    /// `F.prototype = { ... }`), the class of its slots, and where it is declared.
    protos: Vec<(Option<SymbolId>, String, FileId, NodeId, NodeId)>,
    /// Constructor functions: the file, the function's node, optional outer cast
    /// node, and its class.
    ctors: Vec<(FileId, NodeId, Option<NodeId>, String)>,
    /// Prototype descriptor accessors to type-check once bodies are walked.
    accessors: Vec<(String, ProtoAccessor)>,
}

enum CtorProto {
    Sym(SymbolId),
    InlineObj(NodeId),
}

enum IifeCtor {
    Pure(String),
    Runs { class: String, runs: bool, ret_cast: Option<NodeId> },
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
    proto: CtorProto,
}

/// One place an object is made out of a prototype.
struct CreatedWrites {
    made: NodeId,
    own: Vec<Write>,
    accessors: Vec<ProtoAccessor>,
    explicit_target: Option<u32>,
    target: Option<u32>,
}

struct Site {
    file: FileId,
    call: NodeId,
    /// The expression whose value the object is.
    made: NodeId,
    explicit_target: Option<u32>,
    target: Option<u32>,
    proto: String,
    own: Vec<Write>,
    accessors: Vec<ProtoAccessor>,
}

fn collect_proto_this_fns_desc<'a>(desc: &'a ObjectExpression<'a>, out: &mut Vec<&'a Function<'a>>) {
    for prop in &desc.properties {
        let ObjectPropertyKind::ObjectProperty(p) = prop else { continue };
        let Some(name) = p.key.static_name() else { continue };
        if !matches!(name.as_ref(), "value" | "get" | "set") {
            continue;
        }
        if let Expression::FunctionExpression(f) = crate::infer::cast_inner(&p.value)
            && f.this_param.as_deref().and_then(|tp| tp.type_annotation.as_ref()).is_some()
        {
            out.push(f);
        }
    }
}

fn collect_proto_this_fns_obj<'a>(obj: &'a ObjectExpression<'a>, out: &mut Vec<&'a Function<'a>>) {
    for prop in &obj.properties {
        let ObjectPropertyKind::ObjectProperty(p) = prop else { continue };
        if let Expression::FunctionExpression(f) = crate::infer::cast_inner(&p.value)
            && f.this_param.as_deref().and_then(|tp| tp.type_annotation.as_ref()).is_some()
        {
            out.push(f);
        }
    }
}

fn collect_proto_this_fns_expr<'a>(expr: &'a Expression<'a>, out: &mut Vec<&'a Function<'a>>) {
    match crate::infer::cast_inner(expr) {
        Expression::ObjectExpression(obj) => collect_proto_this_fns_obj(obj, out),
        Expression::CallExpression(c) => collect_proto_this_fns_call(c, out),
        _ => {}
    }
}

fn collect_proto_this_fns_call<'a>(c: &'a CallExpression<'a>, out: &mut Vec<&'a Function<'a>>) {
    if is_object_assign(c) {
        for arg in &c.arguments {
            if let Some(e) = arg.as_expression() {
                collect_proto_this_fns_expr(e, out);
            }
        }
    } else if let Some((target, _, desc)) = super::define_property_call(c) {
        collect_proto_this_fns_desc(desc, out);
        collect_proto_this_fns_expr(target, out);
    } else if is_object_define_properties(c) {
        if let Some(base) = c.arguments.first().and_then(|a| a.as_expression()) {
            collect_proto_this_fns_expr(base, out);
        }
        if let Some(Expression::ObjectExpression(desc_map)) =
            c.arguments.get(1).and_then(|a| a.as_expression()).map(Expression::without_parentheses)
        {
            for p in &desc_map.properties {
                let ObjectPropertyKind::ObjectProperty(pr) = p else { continue };
                if let Expression::ObjectExpression(d) = pr.value.without_parentheses() {
                    collect_proto_this_fns_desc(d, out);
                }
            }
        }
    } else if let Some((_, Some(desc_map))) = create_argument(c) {
        for p in &desc_map.properties {
            let ObjectPropertyKind::ObjectProperty(pr) = p else { continue };
            if let Expression::ObjectExpression(d) = pr.value.without_parentheses() {
                collect_proto_this_fns_desc(d, out);
            }
        }
    }
}

fn unwrap_single_result_wrapper_ann<'a>(mut ann: &'a TSType<'a>) -> Option<&'a TSType<'a>> {
    while let TSType::TSParenthesizedType(p) = ann {
        ann = &p.type_annotation;
    }
    let TSType::TSTypeReference(r) = ann else { return None };
    let name = match &r.type_name {
        TSTypeName::IdentifierReference(id) => id.name.as_str(),
        TSTypeName::QualifiedName(q) => q.right.name.as_str(),
        TSTypeName::ThisExpression(_) => return None,
    };
    if !matches!(name, "Effect" | "Promise") {
        return None;
    }
    r.type_arguments.as_ref()?.params.first()
}

fn object_literal_union_tag(obj: &ObjectExpression<'_>, tag: &str, numeric: bool) -> Option<String> {
    for prop in &obj.properties {
        let ObjectPropertyKind::ObjectProperty(pr) = prop else { continue };
        if pr.computed || pr.method || pr.kind != PropertyKind::Init {
            continue;
        }
        if pr.key.static_name().as_deref() != Some(tag) {
            continue;
        }
        let val = crate::infer::cast_inner(&pr.value);
        if !numeric {
            if let Expression::StringLiteral(s) = val {
                return Some(s.value.as_str().to_string());
            }
        } else if let Expression::NumericLiteral(n) = val
            && n.value.fract() == 0.0
            && n.value.is_finite()
            && n.value >= i64::MIN as f64
            && n.value <= i64::MAX as f64
        {
            return Some((n.value as i64).to_string());
        }
    }
    None
}

/// One property a program writes onto a created object.
#[derive(Clone)]
struct Write {
    name: String,
    ty: Ty,
    /// The literal the value is, where it is one.
    lit: Option<Ty>,
    span: Span,
    always: bool,
}

/// Whether `fn_local` is a 0-param, non-async, non-generator function or arrow
/// expression that is the direct callee of a 0-arg `CallExpression` with no
/// enclosing function, arrow, class, or loop up to `Program`.
fn is_single_call_module_iife(nodes: &oxc_semantic::AstNodes<'_>, fn_local: NodeId) -> bool {
    let fn_node_id = match nodes.kind(fn_local) {
        AstKind::Function(f)
            if f.params.items.is_empty()
                && f.params.rest.is_none()
                && !f.r#async
                && !f.generator =>
        {
            f.node_id()
        }
        AstKind::ArrowFunctionExpression(f)
            if f.params.items.is_empty() && f.params.rest.is_none() && !f.r#async =>
        {
            f.node_id()
        }
        _ => return false,
    };
    let mut call_local = None;
    for anc in nodes.ancestor_ids(fn_local) {
        match nodes.kind(anc) {
            AstKind::ParenthesizedExpression(_) => continue,
            AstKind::CallExpression(call)
                if call.arguments.is_empty()
                    && call.callee.without_parentheses().node_id() == fn_node_id =>
            {
                call_local = Some(anc);
                break;
            }
            _ => return false,
        }
    }
    let Some(call_local) = call_local else { return false };
    !nodes.ancestor_ids(call_local).any(|anc| {
        matches!(
            nodes.kind(anc),
            AstKind::Function(_)
                | AstKind::ArrowFunctionExpression(_)
                | AstKind::Class(_)
                | AstKind::ForStatement(_)
                | AstKind::ForInStatement(_)
                | AstKind::ForOfStatement(_)
                | AstKind::WhileStatement(_)
                | AstKind::DoWhileStatement(_)
        )
    })
}

/// Whether `at` sits at module top level or directly inside a single-call
/// module IIFE (with no enclosing loop or other function).
fn is_top_level_or_single_call_iife(nodes: &oxc_semantic::AstNodes<'_>, at: NodeId) -> bool {
    for anc in nodes.ancestor_ids(at) {
        match nodes.kind(anc) {
            AstKind::Function(_) | AstKind::ArrowFunctionExpression(_) => {
                return is_single_call_module_iife(nodes, anc);
            }
            AstKind::Class(_)
            | AstKind::ForStatement(_)
            | AstKind::ForInStatement(_)
            | AstKind::ForOfStatement(_)
            | AstKind::WhileStatement(_)
            | AstKind::DoWhileStatement(_) => return false,
            _ => {}
        }
    }
    true
}

/// Whether `body` contains any `return <expr>;` statement belonging directly
/// to this function (ignoring nested functions and arrows).
fn fn_body_has_valued_return(body: &FunctionBody<'_>) -> bool {
    use oxc_ast_visit::Visit;
    struct Finder {
        found: bool,
    }
    impl<'a> Visit<'a> for Finder {
        fn visit_return_statement(&mut self, r: &ReturnStatement<'a>) {
            if r.argument.is_some() {
                self.found = true;
            }
        }
        fn visit_function(&mut self, _: &Function<'a>, _: oxc_syntax::scope::ScopeFlags) {}
        fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
    }
    let mut finder = Finder { found: false };
    finder.visit_function_body(body);
    finder.found
}

/// Structural AST detector for `SingleShotGen`-shaped iterator classes:
/// - no `super_class`, no `return`/`throw` methods, no accessors or unknown methods
/// - 1-arg constructor setting `this.<val> = p0` and `this.<done> = false`
///   (allowing TS parameter property and/or field initializer `<done> = false`)
/// - `next(a)` matching:
///   - `if (this.<done>) { this.<val> = a; return this } this.<done> = true; return { value: this.<val>, done: false }`
///     (or returning `{ value: a, done: true }` in the done branch)
///   - or ternary `return this.<done> ? { value: a, done: true } : ((this.<done> = true), { value: this.<val>, done: false })`
fn is_single_shot_gen_class(class: &Class<'_>) -> bool {
    if class.heritage.is_some() {
        return false;
    }
    let mut ctor: Option<&Function<'_>> = None;
    let mut next_fn: Option<&Function<'_>> = None;
    let mut done_from_field: Option<String> = None;

    for el in &class.body.body {
        match el {
            ClassElement::PropertyDefinition(p) => {
                if p.r#static {
                    continue;
                }
                let Some(name) = field_name(&p.key) else {
                    return false;
                };
                if let Some(val) = &p.value {
                    if matches!(crate::infer::cast_inner(val), Expression::BooleanLiteral(b) if !b.value) {
                        done_from_field = Some(name);
                    } else {
                        return false;
                    }
                }
            }
            ClassElement::MethodDefinition(m) => {
                if m.r#static {
                    continue;
                }
                match m.kind {
                    MethodDefinitionKind::Constructor => {
                        ctor = Some(m.value.as_ref());
                    }
                    MethodDefinitionKind::Method => match field_name(&m.key).as_deref() {
                        Some("next") => next_fn = Some(m.value.as_ref()),
                        Some("return" | "throw") => return false,
                        Some(k) if k == crate::infer::ITERATOR => {
                            let f = m.value.as_ref();
                            if f.r#async
                                || f.generator
                                || !f.params.items.is_empty()
                                || f.params.rest.is_some()
                            {
                                return false;
                            }
                            let Some(b) = &f.body else { return false };
                            if b.statements.len() != 1 {
                                return false;
                            }
                            let Statement::ReturnStatement(r) = &b.statements[0] else {
                                return false;
                            };
                            let Some(arg) = &r.argument else { return false };
                            if !matches!(crate::infer::cast_inner(arg), Expression::ThisExpression(_)) {
                                return false;
                            }
                        }
                        _ => return false,
                    },
                    MethodDefinitionKind::Get | MethodDefinitionKind::Set => return false,
                }
            }
            ClassElement::StaticBlock(_) | ClassElement::TSIndexSignature(_) => {}
            _ => return false,
        }
    }

    let (Some(ctor), Some(next_fn)) = (ctor, next_fn) else {
        return false;
    };
    if ctor.r#async || ctor.generator || ctor.params.rest.is_some() || ctor.params.items.len() != 1 {
        return false;
    }
    let BindingPattern::BindingIdentifier(p0) = &ctor.params.items[0].pattern else {
        return false;
    };
    let p0_name = p0.name.as_str();
    let mut val_field = super::is_param_property(&ctor.params.items[0]).then(|| p0_name.to_string());
    let mut done_field = done_from_field;
    let Some(ctor_body) = &ctor.body else {
        return false;
    };
    for stmt in &ctor_body.statements {
        let Statement::ExpressionStatement(es) = stmt else {
            return false;
        };
        let Expression::AssignmentExpression(a) = es.expression.without_parentheses() else {
            return false;
        };
        if a.operator != AssignmentOperator::Assign {
            return false;
        }
        let AssignmentTarget::StaticMemberExpression(m) = &a.left else {
            return false;
        };
        if !matches!(m.object.without_parentheses(), Expression::ThisExpression(_)) {
            return false;
        }
        let prop = m.property.name.as_str();
        match crate::infer::cast_inner(&a.right) {
            Expression::Identifier(id) if id.name == p0_name => {
                val_field = Some(prop.to_string());
            }
            Expression::BooleanLiteral(b) if !b.value => {
                done_field = Some(prop.to_string());
            }
            _ => return false,
        }
    }
    let (Some(val_field), Some(done_field)) = (val_field, done_field) else {
        return false;
    };
    if val_field == done_field {
        return false;
    }

    if next_fn.r#async
        || next_fn.generator
        || next_fn.params.rest.is_some()
        || next_fn.params.items.len() != 1
    {
        return false;
    }
    let BindingPattern::BindingIdentifier(a_id) = &next_fn.params.items[0].pattern else {
        return false;
    };
    let a_name = a_id.name.as_str();
    let Some(body) = &next_fn.body else {
        return false;
    };

    let is_this_prop = |e: &Expression<'_>, prop: &str| -> bool {
        matches!(
            crate::infer::cast_inner(e),
            Expression::StaticMemberExpression(m)
                if matches!(m.object.without_parentheses(), Expression::ThisExpression(_))
                    && m.property.name == prop
        )
    };
    let is_this_assign_ident = |e: &Expression<'_>, prop: &str, ident: &str| -> bool {
        matches!(
            crate::infer::cast_inner(e),
            Expression::AssignmentExpression(a)
                if a.operator == AssignmentOperator::Assign
                    && matches!(
                        &a.left,
                        AssignmentTarget::StaticMemberExpression(m)
                            if matches!(m.object.without_parentheses(), Expression::ThisExpression(_))
                                && m.property.name == prop
                    )
                    && matches!(crate::infer::cast_inner(&a.right), Expression::Identifier(id) if id.name == ident)
        )
    };
    let is_this_assign_bool = |e: &Expression<'_>, prop: &str, expected: bool| -> bool {
        matches!(
            crate::infer::cast_inner(e),
            Expression::AssignmentExpression(a)
                if a.operator == AssignmentOperator::Assign
                    && matches!(
                        &a.left,
                        AssignmentTarget::StaticMemberExpression(m)
                            if matches!(m.object.without_parentheses(), Expression::ThisExpression(_))
                                && m.property.name == prop
                    )
                    && matches!(crate::infer::cast_inner(&a.right), Expression::BooleanLiteral(b) if b.value == expected)
        )
    };
    let is_iter_obj = |e: &Expression<'_>, expected_done: bool, check_val: &dyn Fn(&Expression<'_>) -> bool| -> bool {
        let Expression::ObjectExpression(obj) = crate::infer::cast_inner(e) else {
            return false;
        };
        if obj.properties.len() != 2 {
            return false;
        }
        let mut saw_value = false;
        let mut saw_done = false;
        for prop in &obj.properties {
            let ObjectPropertyKind::ObjectProperty(p) = prop else {
                return false;
            };
            if p.kind != PropertyKind::Init {
                return false;
            }
            match p.key.static_name().as_deref() {
                Some("value") => {
                    if !check_val(crate::infer::cast_inner(&p.value)) {
                        return false;
                    }
                    saw_value = true;
                }
                Some("done") => {
                    if !matches!(crate::infer::cast_inner(&p.value), Expression::BooleanLiteral(b) if b.value == expected_done)
                    {
                        return false;
                    }
                    saw_done = true;
                }
                _ => return false,
            }
        }
        saw_value && saw_done
    };
    fn unwrap_block<'s, 'a>(stmts: &'s [Statement<'a>]) -> &'s [Statement<'a>] {
        if let [Statement::BlockStatement(b)] = stmts {
            b.body.as_slice()
        } else {
            stmts
        }
    }
    let is_done_branch = |stmts: &[Statement<'_>]| -> bool {
        match unwrap_block(stmts) {
            [Statement::ExpressionStatement(e0), Statement::ReturnStatement(r1)] => {
                if !is_this_assign_ident(&e0.expression, &val_field, a_name) {
                    return false;
                }
                let Some(arg) = &r1.argument else { return false };
                let inner = crate::infer::cast_inner(arg);
                (val_field == "value"
                    && done_field == "done"
                    && matches!(inner, Expression::ThisExpression(_)))
                    || is_iter_obj(inner, true, &|v| matches!(v, Expression::Identifier(id) if id.name == a_name))
            }
            [Statement::ReturnStatement(r0)] => {
                let Some(arg) = &r0.argument else { return false };
                is_iter_obj(arg, true, &|v| matches!(v, Expression::Identifier(id) if id.name == a_name))
            }
            _ => false,
        }
    };
    let is_yield_branch = |stmts: &[Statement<'_>]| -> bool {
        match unwrap_block(stmts) {
            [Statement::ExpressionStatement(e0), Statement::ReturnStatement(r1)] => {
                if !is_this_assign_bool(&e0.expression, &done_field, true) {
                    return false;
                }
                let Some(arg) = &r1.argument else { return false };
                is_iter_obj(arg, false, &|v| is_this_prop(v, &val_field))
            }
            _ => false,
        }
    };

    match body.statements.as_slice() {
        [Statement::IfStatement(ifs), _, _]
            if ifs.alternate.is_none() && is_this_prop(&ifs.test, &done_field) =>
        {
            is_done_branch(std::slice::from_ref(&ifs.consequent))
                && is_yield_branch(&body.statements[1..])
        }
        [Statement::IfStatement(ifs)] if is_this_prop(&ifs.test, &done_field) => {
            ifs.alternate.as_ref().is_some_and(|alt| {
                is_done_branch(std::slice::from_ref(&ifs.consequent))
                    && is_yield_branch(std::slice::from_ref(alt))
            })
        }
        [Statement::ReturnStatement(r)] => {
            let Some(arg) = &r.argument else { return false };
            let Expression::ConditionalExpression(ce) = crate::infer::cast_inner(arg) else {
                return false;
            };
            if !is_this_prop(&ce.test, &done_field) {
                return false;
            }
            if !is_iter_obj(&ce.consequent, true, &|v| matches!(v, Expression::Identifier(id) if id.name == a_name)) {
                return false;
            }
            let Expression::SequenceExpression(seq) = crate::infer::cast_inner(&ce.alternate) else {
                return false;
            };
            seq.expressions.len() == 2
                && is_this_assign_bool(&seq.expressions[0], &done_field, true)
                && is_iter_obj(&seq.expressions[1], false, &|v| is_this_prop(v, &val_field))
        }
        _ => false,
    }
}

enum ObjIterStatus {
    SingleShot(NodeId),
    NonSingleShot,
    NoOwnIter {
        spread_syms: Vec<SymbolId>,
        has_unknown_spread: bool,
    },
}

impl<'a> Infer<'a> {
    fn sym_in_file(&self, file: FileId, id: &IdentifierReference<'_>) -> Option<SymbolId> {
        let unit = self.graph.unit(file);
        let local = unit.semantic.scoping().get_reference(id.reference_id.get()?).symbol_id()?;
        Some(self.a.aliased(SymbolId::from_usize(unit.sym_base + local.index())))
    }

    fn resolve_export_in_file(&self, mut file: FileId, mut name: String) -> Option<&Export<'a>> {
        for _ in 0..8 {
            let exp = self.exports.get(file as usize)?.get(&name)?;
            if let Some((next_file, next_name)) = &exp.via {
                file = *next_file;
                name = next_name.clone();
            } else {
                return Some(exp);
            }
        }
        None
    }

    fn is_single_shot_iter_fn(
        &self,
        file: FileId,
        f: &Function<'a>,
        single_shot_decls: &HashSet<(FileId, NodeId)>,
    ) -> bool {
        if f.r#async || f.generator || !f.params.items.is_empty() || f.params.rest.is_some() {
            return false;
        }
        let Some(body) = &f.body else { return false };
        if body.statements.len() != 1 {
            return false;
        }
        let Statement::ReturnStatement(r) = &body.statements[0] else {
            return false;
        };
        let Some(arg) = &r.argument else { return false };
        let Expression::NewExpression(ne) = crate::infer::cast_inner(arg) else {
            return false;
        };
        if ne.arguments.len() != 1 {
            return false;
        }
        let Some(first_arg) = ne.arguments[0].as_expression() else {
            return false;
        };
        if !matches!(crate::infer::cast_inner(first_arg), Expression::ThisExpression(_)) {
            return false;
        }
        if let Some(Ty::Class(c)) = self.a.ty.get(&ne.node_id())
            && self.a.single_shot_classes.contains(c)
        {
            return true;
        }
        match ne.callee.without_parentheses() {
            Expression::Identifier(id) => {
                if self
                    .a
                    .class_scope
                    .get(file as usize)
                    .and_then(|m| m.get(id.name.as_str()))
                    .is_some_and(|c| self.a.single_shot_classes.contains(c))
                {
                    return true;
                }
                self.a
                    .generic_class_decls
                    .get(file as usize)
                    .and_then(|m| m.get(id.name.as_str()))
                    .is_some_and(|d| single_shot_decls.contains(d))
            }
            Expression::StaticMemberExpression(m) => {
                let Expression::Identifier(ns) = m.object.without_parentheses() else {
                    return false;
                };
                let Some(ns_sym) = self.sym_in_file(file, ns) else {
                    return false;
                };
                let Some(Dep::File(dep_file)) = self.a.namespaces.get(&ns_sym).copied() else {
                    return false;
                };
                let Some(exp) = self.resolve_export_in_file(dep_file, m.property.name.to_string()) else {
                    return false;
                };
                exp.class
                    .as_ref()
                    .is_some_and(|c| self.a.single_shot_classes.contains(c))
                    || exp
                        .generic_class
                        .as_ref()
                        .is_some_and(|g| single_shot_decls.contains(&(g.file, g.decl.node_id())))
            }
            _ => false,
        }
    }

    fn helper_call_return_expr(&self, file: FileId, call: &'a CallExpression<'a>) -> Option<(FileId, &'a Expression<'a>)> {
        match call.callee.without_parentheses() {
            Expression::Identifier(id) => {
                if let Some(g) = self.generic_fns.get(file as usize).and_then(|m| m.get(id.name.as_str())) {
                    let expr = match g.decl {
                        GenericSyntax::Fn(f) => single_return_expr(f.body.as_deref()?)?,
                        GenericSyntax::Arrow(a) => arrow_return_expr(a)?,
                        _ => return None,
                    };
                    Some((g.file, expr))
                } else {
                    let sym = self.sym_in_file(file, id)?;
                    self.resolve_fn_return_expr(sym)
                }
            }
            Expression::StaticMemberExpression(m) => {
                let Expression::Identifier(ns) = m.object.without_parentheses() else {
                    return None;
                };
                let ns_sym = self.sym_in_file(file, ns)?;
                let Dep::File(dep_file) = *self.a.namespaces.get(&ns_sym)? else {
                    return None;
                };
                let exp = self.resolve_export_in_file(dep_file, m.property.name.to_string())?;
                if let Some(g) = &exp.generic_fn {
                    let expr = match g.decl {
                        GenericSyntax::Fn(f) => single_return_expr(f.body.as_deref()?)?,
                        GenericSyntax::Arrow(a) => arrow_return_expr(a)?,
                        _ => return None,
                    };
                    Some((g.file, expr))
                } else {
                    let sym = exp.var?;
                    self.resolve_fn_return_expr(self.a.aliased(sym))
                }
            }
            _ => None,
        }
    }

    fn expr_is_single_shot_iter_fn(
        &self,
        file: FileId,
        expr: &'a Expression<'a>,
        single_shot_decls: &HashSet<(FileId, NodeId)>,
    ) -> Option<NodeId> {
        match crate::infer::cast_inner(expr) {
            Expression::FunctionExpression(fe) => {
                if self.is_single_shot_iter_fn(file, fe, single_shot_decls) {
                    Some(fe.node_id())
                } else {
                    None
                }
            }
            Expression::Identifier(id) => {
                let sym = self.sym_in_file(file, id)?;
                let i = sym.index();
                let (decl_file, unit) =
                    self.graph.units.iter().enumerate().rev().find(|(_, u)| i >= u.sym_base)?;
                let local = SymbolId::from_usize(i - unit.sym_base);
                let scoping = unit.semantic.scoping();
                if local.index() >= scoping.symbols_len() {
                    return None;
                }
                let decl = scoping.symbol_declaration(local);
                match unit.semantic.nodes().kind(decl) {
                    AstKind::Function(f) => {
                        if self.is_single_shot_iter_fn(decl_file as FileId, f, single_shot_decls) {
                            Some(f.node_id())
                        } else {
                            None
                        }
                    }
                    AstKind::VariableDeclarator(d) => {
                        let AstKind::VariableDeclaration(v) = unit.semantic.nodes().parent_kind(decl) else {
                            return None;
                        };
                        if v.kind != VariableDeclarationKind::Const {
                            return None;
                        }
                        let init = d.init.as_ref()?;
                        let Expression::FunctionExpression(fe) = crate::infer::cast_inner(init) else {
                            return None;
                        };
                        if self.is_single_shot_iter_fn(decl_file as FileId, fe, single_shot_decls) {
                            Some(fe.node_id())
                        } else {
                            None
                        }
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn inspect_object_iter(
        &self,
        file: FileId,
        obj: &'a ObjectExpression<'a>,
        single_shot_decls: &HashSet<(FileId, NodeId)>,
    ) -> ObjIterStatus {
        let mut own: Option<Option<NodeId>> = None;
        let mut spread_syms: Vec<SymbolId> = Vec::new();
        let mut has_unknown_spread = false;
        for prop in &obj.properties {
            match prop {
                ObjectPropertyKind::ObjectProperty(p) => {
                    if super::member_name(&self.a, &p.key).as_deref() == Some(crate::infer::ITERATOR) {
                        spread_syms.clear();
                        has_unknown_spread = false;
                        if p.kind == PropertyKind::Init {
                            own = Some(self.expr_is_single_shot_iter_fn(file, &p.value, single_shot_decls));
                        } else {
                            own = Some(None);
                        }
                    }
                }
                ObjectPropertyKind::SpreadProperty(sp) => {
                    if let Expression::Identifier(id) = crate::infer::cast_inner(&sp.argument)
                        && let Some(sym) = self.sym_in_file(file, id)
                    {
                        spread_syms.push(sym);
                    } else {
                        has_unknown_spread = true;
                    }
                }
            }
        }
        match own {
            Some(None) => ObjIterStatus::NonSingleShot,
            Some(Some(fn_node)) => {
                if spread_syms.is_empty() && !has_unknown_spread {
                    ObjIterStatus::SingleShot(fn_node)
                } else {
                    ObjIterStatus::NonSingleShot
                }
            }
            None => ObjIterStatus::NoOwnIter { spread_syms, has_unknown_spread },
        }
    }

    fn inspect_descriptor_iter(
        &self,
        file: FileId,
        desc: &'a ObjectExpression<'a>,
        single_shot_decls: &HashSet<(FileId, NodeId)>,
    ) -> Option<NodeId> {
        let mut value_expr: Option<&'a Expression<'a>> = None;
        for p in &desc.properties {
            let ObjectPropertyKind::ObjectProperty(pr) = p else { return None };
            match pr.key.static_name().as_deref() {
                Some("get" | "set") => return None,
                Some("value") => value_expr = Some(&pr.value),
                _ => {}
            }
        }
        self.expr_is_single_shot_iter_fn(file, value_expr?, single_shot_decls)
    }

    /// Closed-world structural detector for `SingleShotGen`-backed iterables
    /// (`Effect`, `Option`, `Result`, `Exit`, `Context.Service`, and custom
    /// single-shot yieldables), populating `single_shot_classes`,
    /// `single_shot_protos`, `single_shot_iter_fns`, `non_single_shot_iter_*`,
    /// and `has_unknown_iter_write`.
    pub(super) fn detect_single_shot_iterables(&mut self) {
        let save_file = self.file;
        let mut single_shot_decls: HashSet<(FileId, NodeId)> = HashSet::default();
        for &f in &self.code {
            let unit = self.graph.unit(f);
            for node in unit.semantic.nodes().iter() {
                let AstKind::Class(class) = node.kind() else { continue };
                if is_single_shot_gen_class(class) {
                    single_shot_decls.insert((f, class.node_id()));
                }
            }
        }
        if single_shot_decls.is_empty() {
            return;
        }
        for (cname, &(cfile, cnode, _)) in &self.a.class_declarations {
            if single_shot_decls.contains(&(cfile, cnode)) {
                self.a.single_shot_classes.insert(cname.clone());
            }
        }
        for &(f, cnode) in &single_shot_decls {
            if let Some(home) = self.a.static_home.get(&(f, cnode)) {
                self.a.single_shot_classes.insert(home.clone());
            }
        }
        if self.a.single_shot_classes.is_empty() {
            for &(f, cnode) in &single_shot_decls {
                let unit = self.graph.unit(f);
                if let Some(local) = unit.local_node_id(cnode)
                    && let AstKind::Class(class) = unit.semantic.nodes().kind(local)
                    && let Some(id) = &class.id
                {
                    self.a.single_shot_classes.insert(id.name.to_string());
                }
            }
        }

        // Phase 2: Analyze `proto_objects` and module/local `const` object literals.
        let mut sym_to_proto_class: HashMap<SymbolId, String> = HashMap::default();
        let mut proto_object_inits: HashSet<NodeId> = HashSet::default();
        let mut single_shot_const_syms: HashSet<SymbolId> = HashSet::default();
        let mut non_single_shot_const_syms: HashSet<SymbolId> = HashSet::default();
        let mut proto_spreads: Vec<(String, Option<SymbolId>, Vec<SymbolId>, bool)> = Vec::new();
        let mut const_obj_spreads: Vec<(SymbolId, NodeId, Vec<SymbolId>, bool)> = Vec::new();

        for &f in &self.code.clone() {
            self.file = f;
            let unit = self.graph.unit(f);
            for (local_id, node) in unit.semantic.nodes().iter_enumerated() {
                match node.kind() {
                    AstKind::VariableDeclarator(d) => {
                        let pclass = self.a.proto_objects.get(&d.node_id()).cloned();
                        let sym = match &d.id {
                            BindingPattern::BindingIdentifier(id) => id
                                .symbol_id
                                .get()
                                .map(|local| self.a.aliased(SymbolId::from_usize(unit.sym_base + local.index()))),
                            _ => None,
                        };
                        if let (Some(s), Some(pc)) = (sym, &pclass) {
                            sym_to_proto_class.insert(s, pc.clone());
                        }
                        let Some(init) = &d.init else { continue };
                        let inner = crate::infer::cast_inner(init);
                        if let Some(pc) = pclass {
                            if let Expression::ObjectExpression(obj) = inner {
                                proto_object_inits.insert(obj.node_id());
                                match self.inspect_object_iter(f, obj, &single_shot_decls) {
                                    ObjIterStatus::SingleShot(fn_node) => {
                                        self.a.single_shot_iter_fns.insert(fn_node);
                                        self.a.single_shot_protos.insert(pc);
                                        if let Some(s) = sym {
                                            single_shot_const_syms.insert(s);
                                        }
                                    }
                                    ObjIterStatus::NonSingleShot => {
                                        self.a.non_single_shot_iter_protos.insert(pc);
                                        if let Some(s) = sym {
                                            non_single_shot_const_syms.insert(s);
                                        }
                                    }
                                    ObjIterStatus::NoOwnIter { spread_syms, has_unknown_spread } => {
                                        proto_spreads.push((pc, sym, spread_syms, has_unknown_spread));
                                    }
                                }
                            } else if let Expression::CallExpression(call) = inner {
                                self.classify_proto_call(
                                    f,
                                    call,
                                    &pc,
                                    sym,
                                    0,
                                    &single_shot_decls,
                                    &mut single_shot_const_syms,
                                    &mut non_single_shot_const_syms,
                                    &mut proto_spreads,
                                );
                            }
                        } else if let Some(s) = sym
                            && matches!(
                                unit.semantic.nodes().parent_kind(local_id),
                                AstKind::VariableDeclaration(v) if v.kind == VariableDeclarationKind::Const
                            )
                        {
                            let status = match inner {
                                Expression::ObjectExpression(obj) => {
                                    Some(self.inspect_object_iter(f, obj, &single_shot_decls))
                                }
                                Expression::CallExpression(call) => {
                                    self.classify_call_iter(f, call, 0, &single_shot_decls)
                                }
                                _ => None,
                            };
                            match status {
                                Some(ObjIterStatus::SingleShot(fn_node)) => {
                                    self.a.single_shot_iter_fns.insert(fn_node);
                                    single_shot_const_syms.insert(s);
                                    if let Some(Ty::Shape(sid) | Ty::Iface(sid)) = self.a.ty.get(&inner.node_id()) {
                                        self.a.single_shot_protos.insert(format!("shape:{sid}"));
                                    }
                                }
                                Some(ObjIterStatus::NonSingleShot) => {
                                    non_single_shot_const_syms.insert(s);
                                }
                                Some(ObjIterStatus::NoOwnIter { spread_syms, has_unknown_spread })
                                    if !spread_syms.is_empty()
                                        && (matches!(inner, Expression::ObjectExpression(_)) || !has_unknown_spread) =>
                                {
                                    const_obj_spreads.push((s, inner.node_id(), spread_syms, has_unknown_spread));
                                }
                                _ => {}
                            }
                        }
                    }
                    AstKind::AssignmentExpression(a) => {
                        let Some(pc) = self.a.proto_objects.get(&a.node_id()).cloned() else {
                            continue;
                        };
                        let inner = crate::infer::cast_inner(&a.right);
                        if let Expression::ObjectExpression(obj) = inner {
                            proto_object_inits.insert(obj.node_id());
                            match self.inspect_object_iter(f, obj, &single_shot_decls) {
                                ObjIterStatus::SingleShot(fn_node) => {
                                    self.a.single_shot_iter_fns.insert(fn_node);
                                    self.a.single_shot_protos.insert(pc);
                                }
                                ObjIterStatus::NonSingleShot => {
                                    self.a.non_single_shot_iter_protos.insert(pc);
                                }
                                ObjIterStatus::NoOwnIter { spread_syms, has_unknown_spread } => {
                                    proto_spreads.push((pc, None, spread_syms, has_unknown_spread));
                                }
                            }
                        } else if let Expression::CallExpression(call) = inner {
                            self.classify_proto_call(
                                f,
                                call,
                                &pc,
                                None,
                                0,
                                &single_shot_decls,
                                &mut single_shot_const_syms,
                                &mut non_single_shot_const_syms,
                                &mut proto_spreads,
                            );
                        }
                    }
                    _ => {}
                }
            }
        }

        // Fixpoint propagation across spreads and `proto_parents`.
        let proto_class_set: HashSet<String> = self.a.proto_objects.values().cloned().collect();
        let proto_parents_snap: Vec<(String, String)> =
            self.a.proto_parents.iter().map(|(c, p)| (c.clone(), p.clone())).collect();
        let limit = self.a.classes.len().saturating_add(16);
        for _ in 0..limit {
            let mut changed = false;
            for (pc, sym, spreads, has_unknown) in &proto_spreads {
                if self.a.single_shot_protos.contains(pc) || self.a.non_single_shot_iter_protos.contains(pc) {
                    continue;
                }
                let has_non_ss = *has_unknown
                    || spreads.iter().any(|s| {
                        non_single_shot_const_syms.contains(s)
                            || sym_to_proto_class
                                .get(s)
                                .is_some_and(|p| self.a.non_single_shot_iter_protos.contains(p))
                    });
                if has_non_ss {
                    self.a.non_single_shot_iter_protos.insert(pc.clone());
                    if let Some(s) = sym {
                        non_single_shot_const_syms.insert(*s);
                    }
                    changed = true;
                    continue;
                }
                let has_ss = spreads.iter().any(|s| {
                    single_shot_const_syms.contains(s)
                        || sym_to_proto_class
                            .get(s)
                            .is_some_and(|p| self.a.single_shot_protos.contains(p))
                });
                if has_ss {
                    self.a.single_shot_protos.insert(pc.clone());
                    if let Some(s) = sym {
                        single_shot_const_syms.insert(*s);
                    }
                    changed = true;
                }
            }
            for (sym, obj_node, spreads, has_unknown) in &const_obj_spreads {
                if single_shot_const_syms.contains(sym) || non_single_shot_const_syms.contains(sym) {
                    continue;
                }
                let has_non_ss = *has_unknown
                    || spreads.iter().any(|s| {
                        non_single_shot_const_syms.contains(s)
                            || sym_to_proto_class
                                .get(s)
                                .is_some_and(|p| self.a.non_single_shot_iter_protos.contains(p))
                    });
                if has_non_ss {
                    non_single_shot_const_syms.insert(*sym);
                    changed = true;
                    continue;
                }
                let has_ss = spreads.iter().any(|s| {
                    single_shot_const_syms.contains(s)
                        || sym_to_proto_class
                            .get(s)
                            .is_some_and(|p| self.a.single_shot_protos.contains(p))
                });
                if has_ss {
                    single_shot_const_syms.insert(*sym);
                    if let Some(Ty::Shape(sid) | Ty::Iface(sid)) = self.a.ty.get(obj_node) {
                        self.a.single_shot_protos.insert(format!("shape:{sid}"));
                    }
                    changed = true;
                }
            }
            for (child, parent) in &proto_parents_snap {
                if self.a.single_shot_protos.contains(child)
                    || self.a.non_single_shot_iter_protos.contains(child)
                    || self.a.non_single_shot_iter_classes.contains(child)
                {
                    continue;
                }
                let child_defines_own = self.a.classes.get(child).is_some_and(|ci| {
                    ci.proto.iter().any(|f| f.name == crate::infer::ITERATOR)
                        || ci.methods.contains_key(crate::infer::ITERATOR)
                        || ci.getters.contains_key(crate::infer::ITERATOR)
                        || ci.field(crate::infer::ITERATOR).is_some()
                });
                if child_defines_own {
                    continue;
                }
                if self.a.single_shot_protos.contains(parent) {
                    self.a.single_shot_protos.insert(child.clone());
                    changed = true;
                } else if self.a.non_single_shot_iter_protos.contains(parent) {
                    if proto_class_set.contains(child) {
                        self.a.non_single_shot_iter_protos.insert(child.clone());
                    } else {
                        self.a.non_single_shot_iter_classes.insert(child.clone());
                    }
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }

        // Phase 3: Analyze multi-call factory constructors (`instance_proto` classes).
        let mut local_factory_proto_inits: HashSet<NodeId> = HashSet::default();
        let factory_pairs: Vec<(SymbolId, SymbolId)> =
            self.a.proto_ctor_proto_sym.iter().map(|(&c, &p)| (c, p)).collect();
        for (ctor_sym, proto_sym) in factory_pairs {
            let Some((class, _)) = self.a.proto_ctors.get(&ctor_sym).cloned() else {
                continue;
            };
            let i = proto_sym.index();
            let Some((pfile, unit)) = self.graph.units.iter().enumerate().rev().find(|(_, u)| i >= u.sym_base) else {
                continue;
            };
            let local = SymbolId::from_usize(i - unit.sym_base);
            let scoping = unit.semantic.scoping();
            if local.index() >= scoping.symbols_len() {
                continue;
            }
            let decl = scoping.symbol_declaration(local);
            let AstKind::VariableDeclarator(d) = unit.semantic.nodes().kind(decl) else {
                continue;
            };
            let Some(init) = &d.init else { continue };
            let pfile = pfile as FileId;
            self.file = pfile;
            let inner = crate::infer::cast_inner(init);
            match inner {
                Expression::ObjectExpression(obj) => {
                    local_factory_proto_inits.insert(obj.node_id());
                    match self.inspect_object_iter(pfile, obj, &single_shot_decls) {
                        ObjIterStatus::SingleShot(fn_node) => {
                            self.a.single_shot_iter_fns.insert(fn_node);
                            self.a.single_shot_protos.insert(class);
                        }
                        ObjIterStatus::NonSingleShot => {
                            self.a.non_single_shot_iter_classes.insert(class);
                        }
                        ObjIterStatus::NoOwnIter { spread_syms, has_unknown_spread } => {
                            let has_non_ss = has_unknown_spread
                                || spread_syms.iter().any(|s| {
                                    non_single_shot_const_syms.contains(s)
                                        || sym_to_proto_class
                                            .get(s)
                                            .is_some_and(|p| self.a.non_single_shot_iter_protos.contains(p))
                                });
                            let has_ss = !has_non_ss
                                && spread_syms.iter().any(|s| {
                                    single_shot_const_syms.contains(s)
                                        || sym_to_proto_class
                                            .get(s)
                                            .is_some_and(|p| self.a.single_shot_protos.contains(p))
                                });
                            if has_ss {
                                self.a.single_shot_protos.insert(class);
                            } else if has_non_ss || !spread_syms.is_empty() {
                                self.a.non_single_shot_iter_classes.insert(class);
                            }
                        }
                    }
                }
                Expression::CallExpression(call)
                    if self.call_produces_single_shot_proto(
                        pfile,
                        call,
                        0,
                        &single_shot_decls,
                        &single_shot_const_syms,
                        &non_single_shot_const_syms,
                        &sym_to_proto_class,
                    ) =>
                {
                    self.a.single_shot_protos.insert(class);
                }
                _ => {
                    self.a.non_single_shot_iter_classes.insert(class);
                }
            }
        }

        // Phase 4: Inspect class declarations, mixins, ES5 classes, and overrides.
        for (cname, &(cfile, cnode, _)) in &self.a.class_declarations.clone() {
            let unit = self.graph.unit(cfile);
            let Some(local) = unit.local_node_id(cnode) else { continue };
            let AstKind::Class(class) = unit.semantic.nodes().kind(local) else { continue };
            for el in &class.body.body {
                match el {
                    ClassElement::MethodDefinition(m)
                        if super::member_name(&self.a, &m.key).as_deref()
                            == Some(crate::infer::ITERATOR) =>
                    {
                        if m.value.body.is_none() {
                            continue;
                        }
                        if m.r#static {
                            if m.kind == MethodDefinitionKind::Method
                                && self.is_single_shot_iter_fn(cfile, &m.value, &single_shot_decls)
                            {
                                self.a.single_shot_iter_fns.insert(m.value.node_id());
                                if let Some(mkey) = self
                                    .a
                                    .classes
                                    .get(cname)
                                    .and_then(|ci| ci.static_methods.get(crate::infer::ITERATOR))
                                    .cloned()
                                {
                                    self.a.single_shot_protos.insert(mkey);
                                }
                            }
                        } else if m.kind == MethodDefinitionKind::Method
                            && self.is_single_shot_iter_fn(cfile, &m.value, &single_shot_decls)
                        {
                            self.a.single_shot_iter_fns.insert(m.value.node_id());
                            if let Some(sig) = self
                                .a
                                .classes
                                .get(cname)
                                .and_then(|ci| ci.methods.get(crate::infer::ITERATOR))
                                .cloned()
                            {
                                self.a.single_shot_protos.insert(sig.ll_name);
                            }
                            self.a.single_shot_protos.insert(cname.clone());
                        } else {
                            self.a.non_single_shot_iter_classes.insert(cname.clone());
                        }
                    }
                    ClassElement::PropertyDefinition(p)
                        if super::member_name(&self.a, &p.key).as_deref()
                            == Some(crate::infer::ITERATOR) =>
                    {
                        if p.r#static {
                            if let Some(val) = &p.value
                                && let Some(fn_node) =
                                    self.expr_is_single_shot_iter_fn(cfile, val, &single_shot_decls)
                            {
                                self.a.single_shot_iter_fns.insert(fn_node);
                                self.a.single_shot_protos.insert(format!("static_field:{cname}"));
                            }
                        } else {
                            self.a.non_single_shot_iter_classes.insert(cname.clone());
                        }
                    }
                    _ => {}
                }
            }
        }

        for (cname, members) in &self.a.class_mixins.clone() {
            for m in members {
                if m.name != crate::infer::ITERATOR {
                    continue;
                }
                if m.kind == MixinMemberKind::Method {
                    let unit = self.graph.unit(m.file);
                    if let Some(local) = unit.local_node_id(m.node)
                        && let AstKind::Function(fe) = unit.semantic.nodes().kind(local)
                        && self.is_single_shot_iter_fn(m.file, fe, &single_shot_decls)
                    {
                        self.a.single_shot_iter_fns.insert(m.node);
                        if let Some(sig) = self
                            .a
                            .classes
                            .get(cname)
                            .and_then(|ci| ci.methods.get(crate::infer::ITERATOR))
                            .cloned()
                        {
                            self.a.single_shot_protos.insert(sig.ll_name);
                        }
                        self.a.single_shot_protos.insert(cname.clone());
                        continue;
                    }
                }
                self.a.non_single_shot_iter_classes.insert(cname.clone());
            }
        }

        for (cname, es5) in &self.a.es5_classes.clone() {
            for (mname, fn_node) in &es5.methods {
                if mname != crate::infer::ITERATOR {
                    continue;
                }
                let unit = self.graph.unit(es5.file);
                if let Some(local) = unit.local_node_id(*fn_node)
                    && let AstKind::Function(fe) = unit.semantic.nodes().kind(local)
                    && self.is_single_shot_iter_fn(es5.file, fe, &single_shot_decls)
                {
                    self.a.single_shot_iter_fns.insert(*fn_node);
                    if let Some(sig) = self
                        .a
                        .classes
                        .get(cname)
                        .and_then(|ci| ci.methods.get(crate::infer::ITERATOR))
                        .cloned()
                    {
                        self.a.single_shot_protos.insert(sig.ll_name);
                    }
                    self.a.single_shot_protos.insert(cname.clone());
                } else {
                    self.a.non_single_shot_iter_classes.insert(cname.clone());
                }
            }
        }

        for (ll_name, list) in &self.a.proto_method_overrides {
            for (target, mname, _) in list {
                if mname == crate::infer::ITERATOR && !self.a.single_shot_protos.contains(ll_name) {
                    self.a.non_single_shot_iter_classes.insert(target.clone());
                    self.a.single_shot_protos.remove(target);
                }
            }
        }
        for (&(_scope, call_node), (target, names)) in &self.a.proto_assigns.clone() {
            if !names.iter().any(|n| n == crate::infer::ITERATOR) {
                continue;
            }
            if !self.a.single_shot_protos.contains(target) {
                let is_ss_assign = self.code.clone().into_iter().find_map(|f| {
                    let unit = self.graph.unit(f);
                    let local = unit.local_node_id(call_node)?;
                    let AstKind::CallExpression(call) = unit.semantic.nodes().kind(local) else {
                        return None;
                    };
                    let mut saw_ss = false;
                    for arg in call.arguments.iter().skip(1) {
                        let Some(e) = arg.as_expression() else { return Some(false) };
                        let inner = crate::infer::cast_inner(e);
                        let src_ok = match inner {
                            Expression::ObjectExpression(obj) => {
                                match self.inspect_object_iter(f, obj, &single_shot_decls) {
                                    ObjIterStatus::SingleShot(fn_node) => {
                                        self.a.single_shot_iter_fns.insert(fn_node);
                                        saw_ss = true;
                                        true
                                    }
                                    ObjIterStatus::NonSingleShot => false,
                                    ObjIterStatus::NoOwnIter { spread_syms, has_unknown_spread } => {
                                        if has_unknown_spread
                                            || spread_syms.iter().any(|s| {
                                                non_single_shot_const_syms.contains(s)
                                                    || sym_to_proto_class.get(s).is_some_and(|p| {
                                                        self.a.non_single_shot_iter_protos.contains(p)
                                                    })
                                            })
                                        {
                                            false
                                        } else {
                                            if spread_syms.iter().any(|s| {
                                                single_shot_const_syms.contains(s)
                                                    || sym_to_proto_class.get(s).is_some_and(|p| {
                                                        self.a.single_shot_protos.contains(p)
                                                    })
                                            }) {
                                                saw_ss = true;
                                            }
                                            true
                                        }
                                    }
                                }
                            }
                            Expression::CallExpression(c) => {
                                if self.call_produces_single_shot_proto(
                                    f,
                                    c,
                                    0,
                                    &single_shot_decls,
                                    &single_shot_const_syms,
                                    &non_single_shot_const_syms,
                                    &sym_to_proto_class,
                                ) {
                                    saw_ss = true;
                                    true
                                } else {
                                    false
                                }
                            }
                            Expression::Identifier(id) => {
                                let Some(s) = self.sym_in_file(f, id) else { return Some(false) };
                                if single_shot_const_syms.contains(&s)
                                    || sym_to_proto_class
                                        .get(&s)
                                        .is_some_and(|p| self.a.single_shot_protos.contains(p))
                                {
                                    saw_ss = true;
                                    true
                                } else if non_single_shot_const_syms.contains(&s) {
                                    false
                                } else {
                                    // Local `const proto = makePrimitiveProto(...)` inside an IIFE
                                    // (such as Effect's `YieldableError`).
                                    let si = s.index();
                                    let resolved = self
                                        .graph
                                        .units
                                        .iter()
                                        .enumerate()
                                        .rev()
                                        .find(|(_, u)| si >= u.sym_base)
                                        .and_then(|(df, du)| {
                                            let loc = SymbolId::from_usize(si - du.sym_base);
                                            let sc = du.semantic.scoping();
                                            if loc.index() >= sc.symbols_len() {
                                                return None;
                                            }
                                            let decl = sc.symbol_declaration(loc);
                                            let AstKind::VariableDeclarator(d) = du.semantic.nodes().kind(decl) else {
                                                return None;
                                            };
                                            let init = crate::infer::cast_inner(d.init.as_ref()?);
                                            Some((df as FileId, init))
                                        });
                                    match resolved {
                                        Some((df, Expression::CallExpression(c)))
                                            if self.call_produces_single_shot_proto(
                                                df,
                                                c,
                                                0,
                                                &single_shot_decls,
                                                &single_shot_const_syms,
                                                &non_single_shot_const_syms,
                                                &sym_to_proto_class,
                                            ) =>
                                        {
                                            saw_ss = true;
                                            true
                                        }
                                        _ => false,
                                    }
                                }
                            }
                            _ => false,
                        };
                        if !src_ok {
                            return Some(false);
                        }
                    }
                    Some(saw_ss)
                });
                if is_ss_assign == Some(true) {
                    self.a.single_shot_protos.insert(target.clone());
                    if let Some(sig) = self
                        .a
                        .classes
                        .get(target)
                        .and_then(|ci| ci.methods.get(crate::infer::ITERATOR))
                        .cloned()
                    {
                        self.a.single_shot_protos.insert(sig.ll_name);
                    }
                    if let Some((owner, _)) = self.a.proto_slot(target, crate::infer::ITERATOR) {
                        self.a.single_shot_protos.insert(owner);
                    }
                } else {
                    self.a.non_single_shot_iter_classes.insert(target.clone());
                }
            }
        }

        // Propagate single-shot status down class inheritance chains (in case a
        // subclass appears before its base in `class_order`) before classifying
        // remaining classes with `[Symbol.iterator]`.
        loop {
            let mut grew = false;
            for c in self.a.class_order.clone() {
                if proto_class_set.contains(&c)
                    || self.a.unbuilt_classes.contains(&c)
                    || self.a.single_shot_protos.contains(&c)
                    || self.a.non_single_shot_iter_classes.contains(&c)
                {
                    continue;
                }
                let Some(ci) = self.a.classes.get(&c) else { continue };
                let base_ss = {
                    let mut cur = ci.base.clone();
                    let mut ok = false;
                    let mut depth = 0;
                    while let Some(b) = cur {
                        if depth > 64 {
                            break;
                        }
                        depth += 1;
                        if self.a.single_shot_protos.contains(&b) {
                            ok = true;
                            break;
                        }
                        cur = self.a.classes.get(&b).and_then(|bi| bi.base.clone());
                    }
                    ok
                };
                let method_ss = ci
                    .methods
                    .get(crate::infer::ITERATOR)
                    .is_some_and(|sig| self.a.single_shot_protos.contains(&sig.ll_name));
                let proto_ss = self
                    .a
                    .proto_slot(&c, crate::infer::ITERATOR)
                    .is_some_and(|(owner, _)| {
                        self.a.single_shot_protos.contains(&owner)
                            && !self.a.non_single_shot_iter_protos.contains(&owner)
                    });
                if (method_ss || proto_ss || base_ss) && !ci.getters.contains_key(crate::infer::ITERATOR) {
                    self.a.single_shot_protos.insert(c);
                    grew = true;
                }
            }
            if !grew {
                break;
            }
        }

        for c in self.a.class_order.clone() {
            if proto_class_set.contains(&c) {
                if let Some(ci) = self.a.classes.get(&c)
                    && (ci.proto.iter().any(|f| f.name == crate::infer::ITERATOR)
                        || ci.methods.contains_key(crate::infer::ITERATOR)
                        || ci.getters.contains_key(crate::infer::ITERATOR))
                    && !self.a.single_shot_protos.contains(&c)
                {
                    self.a.non_single_shot_iter_protos.insert(c);
                }
                continue;
            }
            if self.a.unbuilt_classes.contains(&c) || self.a.single_shot_protos.contains(&c) {
                continue;
            }
            let Some(ci) = self.a.classes.get(&c) else { continue };
            let is_abstract_iter = ci
                .abstract_members
                .iter()
                .any(|s| matches!(s, super::VSlot::Method(n) if n == crate::infer::ITERATOR));
            if ci.methods.contains_key(crate::infer::ITERATOR) {
                if !is_abstract_iter {
                    self.a.non_single_shot_iter_classes.insert(c);
                }
            } else if ci.field(crate::infer::ITERATOR).is_some()
                || ci.getters.contains_key(crate::infer::ITERATOR)
                || self.a.proto_slot(&c, crate::infer::ITERATOR).is_some()
            {
                self.a.non_single_shot_iter_classes.insert(c);
            }
        }

        // Phase 5: Scan evaluated files for non-single-shot object literals and
        // dynamic `[Symbol.iterator]` writes.
        let mut scoped_by_node: HashMap<NodeId, Vec<Ty>> = HashMap::default();
        for (&(_, nid), ty) in &self.a.scoped_ty {
            scoped_by_node.entry(nid).or_default().push(ty.clone());
        }
        for &f in &self.code.clone() {
            self.file = f;
            let unit = self.graph.unit(f);
            for node in unit.semantic.nodes().iter() {
                match node.kind() {
                    AstKind::ObjectExpression(obj) => {
                        if proto_object_inits.contains(&obj.node_id())
                            || local_factory_proto_inits.contains(&obj.node_id())
                        {
                            continue;
                        }
                        let may_carry_brand = obj.properties.iter().any(|prop| match prop {
                            ObjectPropertyKind::SpreadProperty(_) => true,
                            ObjectPropertyKind::ObjectProperty(p) => {
                                if let Some(name) = super::member_name(&self.a, &p.key) {
                                    name.starts_with("~effect/")
                                } else {
                                    p.computed
                                        && p.key.as_expression().is_some_and(|ke| {
                                            !matches!(self.a.ty.get(&ke.node_id()).map(Ty::inner), Some(Ty::Symbol))
                                        })
                                }
                            }
                        });
                        for prop in &obj.properties {
                            let ObjectPropertyKind::ObjectProperty(p) = prop else { continue };
                            if p.computed
                                && super::member_name(&self.a, &p.key).is_none()
                                && let Some(ke) = p.key.as_expression()
                                && matches!(self.a.ty.get(&ke.node_id()).map(Ty::inner), Some(Ty::Symbol))
                            {
                                if may_carry_brand {
                                    self.a.has_unknown_iter_write = true;
                                } else {
                                    self.a.has_unbranded_non_single_shot_obj = true;
                                }
                            }
                        }
                        match self.inspect_object_iter(f, obj, &single_shot_decls) {
                            ObjIterStatus::SingleShot(fn_node) => {
                                self.a.single_shot_iter_fns.insert(fn_node);
                                if let Some(Ty::Shape(sid) | Ty::Iface(sid)) = self.a.ty.get(&obj.node_id()) {
                                    self.a.single_shot_protos.insert(format!("shape:{sid}"));
                                }
                                if let Some(tys) = scoped_by_node.get(&obj.node_id()) {
                                    for t in tys {
                                        if let Ty::Shape(sid) | Ty::Iface(sid) = t.inner() {
                                            self.a.single_shot_protos.insert(format!("shape:{sid}"));
                                        }
                                    }
                                }
                            }
                            ObjIterStatus::NonSingleShot => {
                                self.record_non_single_shot_node(obj.node_id(), &scoped_by_node, may_carry_brand);
                            }
                            ObjIterStatus::NoOwnIter { spread_syms, .. } => {
                                if spread_syms.iter().any(|s| {
                                    non_single_shot_const_syms.contains(s)
                                        || sym_to_proto_class
                                            .get(s)
                                            .is_some_and(|p| self.a.non_single_shot_iter_protos.contains(p))
                                }) {
                                    self.record_non_single_shot_node(obj.node_id(), &scoped_by_node, may_carry_brand);
                                }
                            }
                        }
                    }
                    AstKind::AssignmentExpression(a) => {
                        if self.a.es5_skipped_writes.contains(&a.node_id())
                            || self.a.prototype_writes.contains(&a.node_id())
                            || self.a.proto_objects.contains_key(&a.node_id())
                        {
                            continue;
                        }
                        let AssignmentTarget::ComputedMemberExpression(cm) = &a.left else {
                            continue;
                        };
                        let is_iter_key = super::decl::well_known_symbol_of(&cm.expression)
                            == Some(crate::infer::ITERATOR)
                            || self.a.key_name(0, cm.expression.node_id())
                                == Some(crate::infer::ITERATOR);
                        let is_dynamic_sym = !is_iter_key
                            && self.a.key_name(0, cm.expression.node_id()).is_none()
                            && matches!(self.a.ty.get(&cm.expression.node_id()).map(Ty::inner), Some(Ty::Symbol));
                        if !is_iter_key && !is_dynamic_sym {
                            continue;
                        }
                        if is_dynamic_sym
                            && self.a.ty.get(&a.right.node_id()).is_some_and(|t| {
                                matches!(
                                    t.inner(),
                                    Ty::Str
                                        | Ty::StrLit(_)
                                        | Ty::StrSet(_)
                                        | Ty::Num
                                        | Ty::NumSet(_)
                                        | Ty::Bool
                                        | Ty::BoolLit(_)
                                        | Ty::Symbol
                                        | Ty::UniqueSym(_)
                                        | Ty::Null
                                        | Ty::Undef
                                        | Ty::Void
                                )
                            })
                        {
                            continue;
                        }
                        if is_iter_key
                            && let Some(fn_node) =
                                self.expr_is_single_shot_iter_fn(f, &a.right, &single_shot_decls)
                        {
                            self.a.single_shot_iter_fns.insert(fn_node);
                            continue;
                        }
                        self.record_iter_write_target(&cm.object);
                    }
                    AstKind::CallExpression(c) => {
                        if self.a.proto_defines.contains(&c.node_id()) {
                            continue;
                        }
                        let Some((target, key_expr, desc)) = super::define_property_call(c) else {
                            continue;
                        };
                        let is_iter_key = super::decl::well_known_symbol_of(key_expr)
                            == Some(crate::infer::ITERATOR)
                            || self.a.key_name(0, key_expr.node_id()) == Some(crate::infer::ITERATOR);
                        let is_dynamic_sym = !is_iter_key
                            && self.a.key_name(0, key_expr.node_id()).is_none()
                            && matches!(self.a.ty.get(&key_expr.node_id()).map(Ty::inner), Some(Ty::Symbol));
                        if !is_iter_key && !is_dynamic_sym {
                            continue;
                        }
                        if is_dynamic_sym {
                            let non_callable_desc = !desc.properties.iter().any(|p| {
                                matches!(p, ObjectPropertyKind::SpreadProperty(_))
                                    || matches!(
                                        p,
                                        ObjectPropertyKind::ObjectProperty(pr)
                                            if pr.key.static_name().as_deref() == Some("get")
                                    )
                            }) && desc.properties.iter().any(|p| {
                                matches!(
                                    p,
                                    ObjectPropertyKind::ObjectProperty(pr)
                                        if pr.key.static_name().as_deref() == Some("value")
                                            && self.a.ty.get(&pr.value.node_id()).is_some_and(|t| {
                                                matches!(
                                                    t.inner(),
                                                    Ty::Str
                                                        | Ty::StrLit(_)
                                                        | Ty::StrSet(_)
                                                        | Ty::Num
                                                        | Ty::NumSet(_)
                                                        | Ty::Bool
                                                        | Ty::BoolLit(_)
                                                        | Ty::Symbol
                                                        | Ty::UniqueSym(_)
                                                        | Ty::Null
                                                        | Ty::Undef
                                                        | Ty::Void
                                                )
                                            })
                                )
                            });
                            if non_callable_desc {
                                continue;
                            }
                        }
                        if is_iter_key
                            && let Some(fn_node) =
                                self.inspect_descriptor_iter(f, desc, &single_shot_decls)
                        {
                            self.a.single_shot_iter_fns.insert(fn_node);
                            continue;
                        }
                        self.record_iter_write_target(target);
                    }
                    _ => {}
                }
            }
        }
        self.file = save_file;
    }

    fn classify_expr_iter(
        &self,
        file: FileId,
        expr: &'a Expression<'a>,
        depth: u8,
        single_shot_decls: &HashSet<(FileId, NodeId)>,
    ) -> Option<ObjIterStatus> {
        if depth > 6 {
            return None;
        }
        match crate::infer::cast_inner(expr) {
            Expression::ObjectExpression(obj) => {
                Some(self.inspect_object_iter(file, obj, single_shot_decls))
            }
            Expression::Identifier(id) => {
                let s = self.sym_in_file(file, id)?;
                Some(ObjIterStatus::NoOwnIter {
                    spread_syms: vec![s],
                    has_unknown_spread: false,
                })
            }
            Expression::CallExpression(c) => {
                self.classify_call_iter(file, c, depth, single_shot_decls)
            }
            _ => None,
        }
    }

    fn classify_call_iter(
        &self,
        file: FileId,
        call: &'a CallExpression<'a>,
        depth: u8,
        single_shot_decls: &HashSet<(FileId, NodeId)>,
    ) -> Option<ObjIterStatus> {
        if depth > 6 {
            return None;
        }
        if let Some((p_id, descs)) = create_argument(call) {
            if let Some(desc_map) = descs {
                for p in &desc_map.properties {
                    let ObjectPropertyKind::ObjectProperty(pr) = p else { continue };
                    if super::member_name(&self.a, &pr.key).as_deref() == Some(crate::infer::ITERATOR) {
                        return Some(
                            if let Expression::ObjectExpression(d) = pr.value.without_parentheses()
                                && let Some(fn_node) =
                                    self.inspect_descriptor_iter(file, d, single_shot_decls)
                            {
                                ObjIterStatus::SingleShot(fn_node)
                            } else {
                                ObjIterStatus::NonSingleShot
                            },
                        );
                    }
                }
            }
            return self.sym_in_file(file, p_id).map(|psym| ObjIterStatus::NoOwnIter {
                spread_syms: vec![psym],
                has_unknown_spread: false,
            });
        }
        if is_object_define_properties(call) {
            if let Some(desc_expr) = call.arguments.get(1).and_then(|a| a.as_expression())
                && let Expression::ObjectExpression(desc_map) = desc_expr.without_parentheses()
            {
                for p in &desc_map.properties {
                    let ObjectPropertyKind::ObjectProperty(pr) = p else { continue };
                    if super::member_name(&self.a, &pr.key).as_deref() == Some(crate::infer::ITERATOR) {
                        return Some(
                            if let Expression::ObjectExpression(d) = pr.value.without_parentheses()
                                && let Some(fn_node) =
                                    self.inspect_descriptor_iter(file, d, single_shot_decls)
                            {
                                ObjIterStatus::SingleShot(fn_node)
                            } else {
                                ObjIterStatus::NonSingleShot
                            },
                        );
                    }
                }
            }
            let base_expr = call.arguments.first().and_then(|a| a.as_expression())?;
            return self.classify_expr_iter(file, base_expr, depth + 1, single_shot_decls);
        }
        if is_object_assign(call) {
            let mut spreads = Vec::new();
            let mut has_unknown = false;
            let mut own: Option<Option<NodeId>> = None;
            for arg in &call.arguments {
                let Some(e) = arg.as_expression() else {
                    has_unknown = true;
                    continue;
                };
                match self.classify_expr_iter(file, e, depth + 1, single_shot_decls) {
                    Some(ObjIterStatus::SingleShot(fn_node)) => {
                        spreads.clear();
                        has_unknown = false;
                        own = Some(Some(fn_node));
                    }
                    Some(ObjIterStatus::NonSingleShot) => {
                        spreads.clear();
                        has_unknown = false;
                        own = Some(None);
                    }
                    Some(ObjIterStatus::NoOwnIter { spread_syms, has_unknown_spread }) => {
                        spreads.extend(spread_syms);
                        has_unknown |= has_unknown_spread;
                    }
                    None => {
                        has_unknown = true;
                    }
                }
            }
            return Some(match own {
                Some(Some(fn_node)) if spreads.is_empty() && !has_unknown => {
                    ObjIterStatus::SingleShot(fn_node)
                }
                Some(None) => ObjIterStatus::NonSingleShot,
                _ => ObjIterStatus::NoOwnIter {
                    spread_syms: spreads,
                    has_unknown_spread: has_unknown,
                },
            });
        }
        if let Some((fn_file, ret_expr)) = self.helper_call_return_expr(file, call) {
            return self.classify_expr_iter(fn_file, ret_expr, depth + 1, single_shot_decls);
        }
        None
    }

    #[expect(clippy::too_many_arguments)]
    fn classify_proto_call(
        &mut self,
        file: FileId,
        call: &'a CallExpression<'a>,
        pclass: &str,
        sym: Option<SymbolId>,
        depth: u8,
        single_shot_decls: &HashSet<(FileId, NodeId)>,
        single_shot_const_syms: &mut HashSet<SymbolId>,
        non_single_shot_const_syms: &mut HashSet<SymbolId>,
        proto_spreads: &mut Vec<(String, Option<SymbolId>, Vec<SymbolId>, bool)>,
    ) {
        let Some(status) = self.classify_call_iter(file, call, depth, single_shot_decls) else {
            return;
        };
        match status {
            ObjIterStatus::SingleShot(fn_node) => {
                self.a.single_shot_iter_fns.insert(fn_node);
                self.a.single_shot_protos.insert(pclass.to_string());
                if let Some(s) = sym {
                    single_shot_const_syms.insert(s);
                }
            }
            ObjIterStatus::NonSingleShot => {
                self.a.non_single_shot_iter_protos.insert(pclass.to_string());
                if let Some(s) = sym {
                    non_single_shot_const_syms.insert(s);
                }
            }
            ObjIterStatus::NoOwnIter { spread_syms, has_unknown_spread } => {
                if !spread_syms.is_empty() || has_unknown_spread {
                    proto_spreads.push((pclass.to_string(), sym, spread_syms, has_unknown_spread));
                }
            }
        }
    }

    fn call_produces_single_shot_proto(
        &self,
        file: FileId,
        call: &'a CallExpression<'a>,
        depth: u8,
        single_shot_decls: &HashSet<(FileId, NodeId)>,
        single_shot_const_syms: &HashSet<SymbolId>,
        non_single_shot_const_syms: &HashSet<SymbolId>,
        sym_to_proto_class: &HashMap<SymbolId, String>,
    ) -> bool {
        match self.classify_call_iter(file, call, depth, single_shot_decls) {
            Some(ObjIterStatus::SingleShot(_)) => true,
            Some(ObjIterStatus::NonSingleShot) | None => false,
            Some(ObjIterStatus::NoOwnIter { spread_syms, has_unknown_spread }) => {
                !has_unknown_spread
                    && !spread_syms.iter().copied().any(|s| {
                        let s = self.a.aliased(s);
                        non_single_shot_const_syms.contains(&s)
                            || sym_to_proto_class
                                .get(&s)
                                .is_some_and(|p| self.a.non_single_shot_iter_protos.contains(p))
                    })
                    && spread_syms.iter().copied().any(|s| {
                        let s = self.a.aliased(s);
                        single_shot_const_syms.contains(&s)
                            || sym_to_proto_class
                                .get(&s)
                                .is_some_and(|p| self.a.single_shot_protos.contains(p))
                    })
            }
        }
    }

    fn record_non_single_shot_ty(&mut self, t: &Ty, may_carry_brand: bool) {
        match t.inner() {
            Ty::Shape(s) | Ty::Iface(s) => {
                self.a.non_single_shot_iter_shapes.insert(*s);
            }
            Ty::Class(c) => {
                self.a.non_single_shot_iter_classes.insert(c.clone());
                self.a.single_shot_protos.remove(c);
            }
            Ty::Dict(_) | Ty::Any | Ty::Unknown => {
                if may_carry_brand {
                    self.a.has_unknown_iter_write = true;
                } else {
                    self.a.has_unbranded_non_single_shot_obj = true;
                }
            }
            _ => {}
        }
    }

    fn record_non_single_shot_node(
        &mut self,
        nid: NodeId,
        scoped_by_node: &HashMap<NodeId, Vec<Ty>>,
        may_carry_brand: bool,
    ) {
        if let Some(ty) = self.a.ty.get(&nid).cloned() {
            self.record_non_single_shot_ty(&ty, may_carry_brand);
        }
        if let Some(tys) = scoped_by_node.get(&nid) {
            for t in tys {
                self.record_non_single_shot_ty(t, may_carry_brand);
            }
        }
    }

    fn record_iter_write_target(&mut self, target: &'a Expression<'a>) {
        if let Some(owner) = prototype_owner(target)
            && let Some(cname) = self.class_value(owner)
        {
            self.a.non_single_shot_iter_classes.insert(cname.clone());
            self.a.single_shot_protos.remove(&cname);
            return;
        }
        match self.a.ty.get(&target.node_id()).cloned().as_ref().map(Ty::inner) {
            Some(Ty::Class(c)) => {
                self.a.non_single_shot_iter_classes.insert(c.clone());
                self.a.single_shot_protos.remove(c);
            }
            Some(Ty::Shape(s) | Ty::Iface(s)) => {
                self.a.non_single_shot_iter_shapes.insert(*s);
            }
            _ => {
                self.a.has_unknown_iter_write = true;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Prototype-Factory Recognition & Call-Site Specialization
// ---------------------------------------------------------------------------

#[derive(Clone)]
enum FactoryTemplateKey {
    Static(String),
    OptionsProp(String),
}

#[derive(Clone)]
enum FactoryTemplateVal {
    OptionsProp {
        key: String,
        /// `(prop_idx_in_proto_obj, rhs_node)` when written as `options[k] ?? default`.
        default: Option<(usize, NodeId)>,
    },
    InlineMethod(NodeId),
    Expr {
        prop_idx: usize,
        node: NodeId,
    },
}

#[derive(Clone)]
struct FactoryTemplateProp {
    key: FactoryTemplateKey,
    val: FactoryTemplateVal,
}

#[derive(Clone)]
struct FactoryTemplateAccessor {
    key: FactoryTemplateKey,
    is_get: bool,
    fn_node: NodeId,
}

#[derive(Clone)]
struct RecognizedFactory {
    factory_file: FileId,
    factory_fn: NodeId,
    options_sym: SymbolId,
    proto_file: FileId,
    proto_obj: NodeId,
    proto_options_sym: SymbolId,
    base_proto_sym: Option<SymbolId>,
    pre_consts: Vec<(SymbolId, NodeId)>,
    props: Vec<FactoryTemplateProp>,
    accessors: Vec<FactoryTemplateAccessor>,
    ctor_name: String,
    ctor_fn: NodeId,
    ctor_runs: bool,
    ctor_writes: Vec<(Write, Option<usize>)>,
    ret_fn_node: NodeId,
    /// `true` when the `Proto` expression (or helper return / argument) carries
    /// an explicit `as any` / `as unknown` assertion bridging method return types.
    proto_erased: bool,
}

fn expr_casts_any(mut e: &Expression<'_>) -> bool {
    loop {
        match e {
            Expression::ParenthesizedExpression(p) => e = &p.expression,
            Expression::TSAsExpression(a) => {
                if matches!(a.type_annotation, TSType::TSAnyKeyword(_)) {
                    return true;
                }
                e = &a.expression;
            }
            Expression::TSTypeAssertion(a) => {
                if matches!(a.type_annotation, TSType::TSAnyKeyword(_)) {
                    return true;
                }
                e = &a.expression;
            }
            Expression::TSNonNullExpression(n) => e = &n.expression,
            Expression::TSSatisfiesExpression(s) => e = &s.expression,
            _ => return false,
        }
    }
}

#[derive(Clone, Copy)]
struct OptionsUse {
    used: bool,
    safe: bool,
}

struct FactorySiteCandidate {
    site_file: FileId,
    declarator: NodeId,
    site_sym: SymbolId,
    call_node: NodeId,
    arg_obj_node: NodeId,
    factory_fn: NodeId,
}

impl<'a> Infer<'a> {
    /// Discover all prototype-factory functions (built on `local_factory_proto_const`
    /// constructors) and specialize their module-top-level / single-call-IIFE call sites
    /// into concrete static-prototype classes with concrete `this`.
    fn specialize_prototype_factories(&mut self) {
        let factories = self.recognize_prototype_factories();
        if factories.is_empty() {
            return;
        }
        let save_file = self.file;
        let mut site_counts: HashMap<String, usize> = HashMap::default();
        let files = self.code.clone();
        for f in files {
            self.file = f;
            let candidates: Vec<FactorySiteCandidate> = {
                let unit = self.graph.unit(f);
                let nodes = unit.semantic.nodes();
                let mut found = Vec::new();
                for (local_id, node) in nodes.iter_enumerated() {
                    let AstKind::VariableDeclarator(d) = node.kind() else { continue };
                    let AstKind::VariableDeclaration(v) = nodes.parent_kind(local_id) else {
                        continue;
                    };
                    if v.kind != VariableDeclarationKind::Const || v.declare {
                        continue;
                    }
                    if !is_top_level_or_single_call_iife(nodes, local_id) {
                        continue;
                    }
                    let BindingPattern::BindingIdentifier(id) = &d.id else { continue };
                    let Some(local_sym) = id.symbol_id.get() else { continue };
                    let site_sym = self.global_sym(local_sym);
                    let Some(init) = &d.init else { continue };
                    let Expression::CallExpression(call) = crate::infer::cast_inner(init) else {
                        continue;
                    };
                    if call.optional || call.arguments.len() != 1 {
                        continue;
                    }
                    let Some(arg_expr) = call.arguments[0].as_expression() else { continue };
                    let Expression::ObjectExpression(arg_obj) = crate::infer::cast_inner(arg_expr)
                    else {
                        continue;
                    };
                    let Some(factory_fn) = self.resolve_factory_callee(call) else { continue };
                    if !factories.contains_key(&factory_fn) {
                        continue;
                    }
                    found.push(FactorySiteCandidate {
                        site_file: f,
                        declarator: d.node_id(),
                        site_sym,
                        call_node: call.node_id(),
                        arg_obj_node: arg_obj.node_id(),
                        factory_fn,
                    });
                }
                found
            };

            for cand in candidates {
                let factory = factories[&cand.factory_fn].clone();
                self.specialize_factory_site(cand, &factory, &mut site_counts);
            }
        }
        self.file = save_file;
        self.collect_factory_site_aliases();
    }

    fn resolve_factory_callee(&self, call: &'a CallExpression<'a>) -> Option<NodeId> {
        match call.callee.without_parentheses() {
            Expression::Identifier(id) => {
                if let Some(g) = self.generic_fns[self.file as usize].get(id.name.as_str()) {
                    return Some(g.body.as_ref().map_or(g.decl.node_id(), |(_, b)| b.node_id()));
                }
                let sym = self.a.aliased(self.sym_of(id)?);
                self.fn_decl_node_of_sym(sym)
            }
            Expression::StaticMemberExpression(m) => {
                let Expression::Identifier(ns) = m.object.without_parentheses() else {
                    return None;
                };
                let dep_file = self.namespace_file(ns)?;
                let export = self.exports[dep_file as usize].get(m.property.name.as_str())?;
                if let Some(g) = &export.generic_fn {
                    return Some(g.body.as_ref().map_or(g.decl.node_id(), |(_, b)| b.node_id()));
                }
                let sym = self.a.aliased(export.var?);
                self.fn_decl_node_of_sym(sym)
            }
            _ => None,
        }
    }

    fn fn_decl_node_of_sym(&self, sym: SymbolId) -> Option<NodeId> {
        let i = sym.index();
        let (_, unit) = self.graph.units.iter().enumerate().rev().find(|(_, u)| i >= u.sym_base)?;
        let local = SymbolId::from_usize(i - unit.sym_base);
        let scoping = unit.semantic.scoping();
        if local.index() >= scoping.symbols_len() {
            return None;
        }
        let decl = scoping.symbol_declaration(local);
        match unit.semantic.nodes().kind(decl) {
            AstKind::Function(f) => Some(f.node_id()),
            AstKind::VariableDeclarator(d) => match crate::infer::cast_inner(d.init.as_ref()?) {
                Expression::ArrowFunctionExpression(a) => Some(a.node_id()),
                Expression::FunctionExpression(f) => Some(f.node_id()),
                _ => None,
            },
            _ => None,
        }
    }

    fn recognize_prototype_factories(&mut self) -> HashMap<NodeId, RecognizedFactory> {
        let mut out: HashMap<NodeId, RecognizedFactory> = HashMap::default();
        let pairs: Vec<(SymbolId, SymbolId)> = self
            .a
            .proto_ctor_proto_sym
            .iter()
            .map(|(&c, &p)| (c, p))
            .collect();
        let save_file = self.file;
        for (ctor_sym, proto_sym) in pairs {
            let Some((ctor_class, ctor_runs)) = self.a.proto_ctors.get(&ctor_sym).cloned() else {
                continue;
            };
            let i = ctor_sym.index();
            let Some((f_idx, _)) = self
                .graph
                .units
                .iter()
                .enumerate()
                .rev()
                .find(|(_, u)| i >= u.sym_base)
            else {
                continue;
            };
            let ffile = f_idx as FileId;
            self.file = ffile;
            if let Some(factory) = self.match_prototype_factory(ffile, ctor_sym, proto_sym, &ctor_class, ctor_runs) {
                out.insert(factory.factory_fn, factory);
            }
        }
        self.file = save_file;
        out
    }

    fn match_prototype_factory(
        &mut self,
        ffile: FileId,
        ctor_sym: SymbolId,
        proto_sym: SymbolId,
        ctor_class: &str,
        ctor_runs: bool,
    ) -> Option<RecognizedFactory> {
        let graph = self.graph;
        let unit = graph.unit(ffile);
        let ctor_local = SymbolId::from_usize(ctor_sym.index() - unit.sym_base);
        let proto_local = SymbolId::from_usize(proto_sym.index() - unit.sym_base);
        let scoping = unit.semantic.scoping();
        let nodes = unit.semantic.nodes();
        if ctor_local.index() >= scoping.symbols_len() || proto_local.index() >= scoping.symbols_len() {
            return None;
        }
        let proto_decl = scoping.symbol_declaration(proto_local);
        let proto_v_node = nodes.parent_id(proto_decl);
        let body_node = nodes.parent_id(proto_v_node);
        let AstKind::FunctionBody(body) = nodes.kind(body_node) else {
            return None;
        };
        let enclosing_local = nodes.parent_id(body_node);
        // Must be a module-level function declaration or `const F = (...) => { ... }` / `function(...)`.
        let (factory_fn, options_local_sym) = match nodes.kind(enclosing_local) {
            AstKind::Function(f) => {
                if f.r#async || f.generator || f.params.rest.is_some() || f.params.items.len() != 1 {
                    return None;
                }
                let p = &f.params.items[0];
                if p.initializer.is_some() {
                    return None;
                }
                let BindingPattern::BindingIdentifier(pid) = &p.pattern else {
                    return None;
                };
                if !is_top_level_or_single_call_iife(nodes, enclosing_local) {
                    return None;
                }
                (f.node_id(), pid.symbol_id.get()?)
            }
            AstKind::ArrowFunctionExpression(a) => {
                if a.r#async || a.params.rest.is_some() || a.params.items.len() != 1 {
                    return None;
                }
                let p = &a.params.items[0];
                if p.initializer.is_some() {
                    return None;
                }
                let BindingPattern::BindingIdentifier(pid) = &p.pattern else {
                    return None;
                };
                if !is_top_level_or_single_call_iife(nodes, enclosing_local) {
                    return None;
                }
                (a.node_id(), pid.symbol_id.get()?)
            }
            _ => return None,
        };
        let options_sym = self.global_sym(options_local_sym);

        // Locate constructor AST node.
        let ctor_decl_local = scoping.symbol_declaration(ctor_local);
        let ctor_fn = match nodes.kind(ctor_decl_local) {
            AstKind::Function(f) => f.node_id(),
            AstKind::VariableDeclarator(d) => match crate::infer::cast_inner(d.init.as_ref()?) {
                Expression::FunctionExpression(f) => f.node_id(),
                _ => return None,
            },
            _ => return None,
        };

        // Classify every statement in `body.statements`:
        //   0+ pre-Proto `const`s
        //   `const Proto = <init>`
        //   ctor declaration (`const C = function...` or `function C...`)
        //   `C.prototype = Proto`
        //   final `return <wrapper or C>`
        let (last_stmt, prefix) = body.statements.split_last()?;
        let Statement::ReturnStatement(ret_stmt) = last_stmt else {
            return None;
        };
        let ret_arg = ret_stmt.argument.as_ref()?;
        let ret_fn_node = self.match_factory_return(ret_arg, ctor_sym)?;

        let mut pre_consts: Vec<(SymbolId, NodeId)> = Vec::new();
        let mut proto_init_raw: Option<&'a Expression<'a>> = None;
        let mut proto_init_expr: Option<&'a Expression<'a>> = None;
        let mut saw_ctor = false;
        let mut saw_proto_write = false;

        for st in prefix {
            match st {
                Statement::VariableDeclaration(vd) if vd.kind == VariableDeclarationKind::Const => {
                    for d in &vd.declarations {
                        let BindingPattern::BindingIdentifier(id) = &d.id else {
                            return None;
                        };
                        let sym = self.global_sym(id.symbol_id.get()?);
                        let init = d.init.as_ref()?;
                        if sym == proto_sym {
                            if proto_init_expr.is_some() {
                                return None;
                            }
                            proto_init_raw = Some(init);
                            proto_init_expr = Some(crate::infer::cast_inner(init));
                        } else if sym == ctor_sym {
                            if proto_init_expr.is_none() || saw_ctor {
                                return None;
                            }
                            saw_ctor = true;
                        } else if proto_init_expr.is_none() {
                            pre_consts.push((sym, d.node_id()));
                        } else {
                            // Unrecognized const after Proto.
                            return None;
                        }
                    }
                }
                Statement::FunctionDeclaration(f) => {
                    let Some(id) = &f.id else { return None };
                    let sym = self.global_sym(id.symbol_id.get()?);
                    if sym == ctor_sym && proto_init_expr.is_some() && !saw_ctor {
                        saw_ctor = true;
                    } else {
                        return None;
                    }
                }
                Statement::ExpressionStatement(es) => {
                    let expr_id = es.expression.without_parentheses().node_id();
                    if self.a.prototype_writes.contains(&expr_id) && saw_ctor && !saw_proto_write {
                        saw_proto_write = true;
                    } else {
                        return None;
                    }
                }
                _ => return None,
            }
        }
        let proto_init_raw = proto_init_raw?;
        let proto_init_expr = proto_init_expr?;
        if !saw_ctor || !saw_proto_write {
            return None;
        }

        // Resolve `Proto` template: direct ObjectExpression or helper call `H(options)`.
        let (proto_file, proto_obj_expr, proto_options_sym, helper_erased) = match proto_init_expr {
            Expression::ObjectExpression(obj) => (ffile, &**obj, options_sym, false),
            Expression::CallExpression(call) => self.resolve_proto_helper_call(call, options_sym)?,
            _ => return None,
        };
        let proto_erased = expr_casts_any(proto_init_raw) || helper_erased;

        // Parse the prototype ObjectExpression template in `proto_file`.
        let save_file = self.file;
        self.file = proto_file;
        let parsed = self.parse_proto_template(proto_obj_expr, proto_options_sym);
        self.file = save_file;
        let (base_proto_sym, props, accessors) = parsed?;

        // Extract constructor writes along with parameter-forwarding indices.
        self.file = ffile;
        let ctor_writes = self.constructor_writes_with_params(ctor_fn);

        Some(RecognizedFactory {
            factory_file: ffile,
            factory_fn,
            options_sym,
            proto_file,
            proto_obj: proto_obj_expr.node_id(),
            proto_options_sym,
            base_proto_sym,
            pre_consts,
            props,
            accessors,
            ctor_name: ctor_class.to_string(),
            ctor_fn,
            ctor_runs,
            ctor_writes,
            ret_fn_node,
            proto_erased,
        })
    }

    /// Match the factory's final `return` expression:
    /// - `return function(...a) { return new C(...a) }`
    /// - `return (...a) => new C(...a)` (or `{ return new C(...a) }`)
    /// - `return C`
    ///
    /// Returns the `NodeId` of the returned function/arrow (or `ctor` identifier node).
    fn match_factory_return(&self, ret_arg: &'a Expression<'a>, ctor_sym: SymbolId) -> Option<NodeId> {
        let inner = crate::infer::cast_inner(ret_arg);
        match inner {
            Expression::Identifier(id) if self.sym_of(id) == Some(ctor_sym) => Some(id.node_id()),
            Expression::FunctionExpression(f) => {
                if f.r#async || f.generator || f.params.rest.is_some() {
                    return None;
                }
                let body = f.body.as_ref()?;
                let ret = single_return_expr(body)?;
                self.matches_new_forwarding(ret, ctor_sym, &f.params)?;
                Some(f.node_id())
            }
            Expression::ArrowFunctionExpression(a) => {
                if a.r#async || a.params.rest.is_some() {
                    return None;
                }
                let ret = arrow_return_expr(a)?;
                self.matches_new_forwarding(ret, ctor_sym, &a.params)?;
                Some(a.node_id())
            }
            _ => None,
        }
    }

    fn matches_new_forwarding(
        &self,
        ret: &'a Expression<'a>,
        ctor_sym: SymbolId,
        params: &'a FormalParameters<'a>,
    ) -> Option<()> {
        let Expression::NewExpression(ne) = crate::infer::cast_inner(ret) else {
            return None;
        };
        let Expression::Identifier(callee) = ne.callee.without_parentheses() else {
            return None;
        };
        if self.sym_of(callee) != Some(ctor_sym) {
            return None;
        }
        if ne.arguments.len() != params.items.len() {
            return None;
        }
        for (param, arg) in params.items.iter().zip(&ne.arguments) {
            if param.initializer.is_some() {
                return None;
            }
            let BindingPattern::BindingIdentifier(pid) = &param.pattern else {
                return None;
            };
            let p_sym = self.global_sym(pid.symbol_id.get()?);
            let arg_expr = arg.as_expression()?;
            let Expression::Identifier(aid) = crate::infer::cast_inner(arg_expr) else {
                return None;
            };
            if self.sym_of(aid) != Some(p_sym) {
                return None;
            }
        }
        Some(())
    }

    /// Resolve `H(options)` where `H` is a single-parameter function/arrow whose
    /// single return expression (after casts) is an `ObjectExpression`.
    fn resolve_proto_helper_call(
        &self,
        call: &'a CallExpression<'a>,
        options_sym: SymbolId,
    ) -> Option<(FileId, &'a ObjectExpression<'a>, SymbolId, bool)> {
        if call.optional || call.arguments.len() != 1 {
            return None;
        }
        let arg = call.arguments[0].as_expression()?;
        let arg_erased = expr_casts_any(arg);
        let Expression::Identifier(arg_id) = crate::infer::cast_inner(arg) else {
            return None;
        };
        if self.sym_of(arg_id) != Some(options_sym) {
            return None;
        }
        let (hfile, hparams, hret): (FileId, &'a FormalParameters<'a>, &'a Expression<'a>) =
            match call.callee.without_parentheses() {
                Expression::Identifier(id) => {
                    if let Some(g) = self.generic_fns[self.file as usize].get(id.name.as_str()) {
                        let (gfile, gsyn) = g.body.as_ref().map_or((g.file, g.decl), |(bf, b)| (*bf, *b));
                        let (ps, expr) = match gsyn {
                            GenericSyntax::Fn(f) => (&f.params, single_return_expr(f.body.as_deref()?)?),
                            GenericSyntax::Arrow(a) => (&a.params, arrow_return_expr(a)?),
                            _ => return None,
                        };
                        (gfile, ps, expr)
                    } else {
                        let sym = self.a.aliased(self.sym_of(id)?);
                        self.resolve_fn_params_and_return(sym)?
                    }
                }
                Expression::StaticMemberExpression(m) => {
                    let Expression::Identifier(ns) = m.object.without_parentheses() else {
                        return None;
                    };
                    let dep_file = self.namespace_file(ns)?;
                    let export = self.exports[dep_file as usize].get(m.property.name.as_str())?;
                    if let Some(g) = &export.generic_fn {
                        let (gfile, gsyn) = g.body.as_ref().map_or((g.file, g.decl), |(bf, b)| (*bf, *b));
                        let (ps, expr) = match gsyn {
                            GenericSyntax::Fn(f) => (&f.params, single_return_expr(f.body.as_deref()?)?),
                            GenericSyntax::Arrow(a) => (&a.params, arrow_return_expr(a)?),
                            _ => return None,
                        };
                        (gfile, ps, expr)
                    } else {
                        let sym = self.a.aliased(export.var?);
                        self.resolve_fn_params_and_return(sym)?
                    }
                }
                _ => return None,
            };
        if hparams.rest.is_some() || hparams.items.len() != 1 || hparams.items[0].initializer.is_some() {
            return None;
        }
        let BindingPattern::BindingIdentifier(hpid) = &hparams.items[0].pattern else {
            return None;
        };
        let hunit = self.graph.unit(hfile);
        let h_opt_sym = SymbolId::from_usize(hunit.sym_base + hpid.symbol_id.get()?.index());
        let ret_erased = expr_casts_any(hret);
        let Expression::ObjectExpression(obj) = crate::infer::cast_inner(hret) else {
            return None;
        };
        Some((hfile, &**obj, h_opt_sym, arg_erased || ret_erased))
    }

    fn resolve_fn_params_and_return(
        &self,
        sym: SymbolId,
    ) -> Option<(FileId, &'a FormalParameters<'a>, &'a Expression<'a>)> {
        let i = sym.index();
        let (file, unit) = self.graph.units.iter().enumerate().rev().find(|(_, u)| i >= u.sym_base)?;
        let local = SymbolId::from_usize(i - unit.sym_base);
        let scoping = unit.semantic.scoping();
        if local.index() >= scoping.symbols_len() {
            return None;
        }
        let declared = scoping.symbol_declaration(local);
        let (ps, expr) = match unit.semantic.nodes().kind(declared) {
            AstKind::Function(f) => (&f.params, single_return_expr(f.body.as_deref()?)?),
            AstKind::VariableDeclarator(d) => match crate::infer::cast_inner(d.init.as_ref()?) {
                Expression::ArrowFunctionExpression(a) => (&a.params, arrow_return_expr(a)?),
                Expression::FunctionExpression(f) => (&f.params, single_return_expr(f.body.as_deref()?)?),
                _ => return None,
            },
            _ => return None,
        };
        Some((file as FileId, ps, expr))
    }

    /// Match `options.k` or `options[<static_key>]` for `options_sym` in `self.file`.
    fn options_member_key(&mut self, expr: &'a Expression<'a>, options_sym: SymbolId) -> Option<String> {
        match crate::infer::cast_inner(expr) {
            Expression::StaticMemberExpression(m) => {
                let Expression::Identifier(id) = crate::infer::cast_inner(&m.object) else {
                    return None;
                };
                (self.sym_of(id) == Some(options_sym)).then(|| m.property.name.to_string())
            }
            Expression::ComputedMemberExpression(m) => {
                let Expression::Identifier(id) = crate::infer::cast_inner(&m.object) else {
                    return None;
                };
                if self.sym_of(id) != Some(options_sym) {
                    return None;
                }
                self.key_name_of(&m.expression)
            }
            _ => None,
        }
    }

    fn parse_proto_template(
        &mut self,
        obj: &'a ObjectExpression<'a>,
        options_sym: SymbolId,
    ) -> Option<(Option<SymbolId>, Vec<FactoryTemplateProp>, Vec<FactoryTemplateAccessor>)> {
        let mut base_proto_sym: Option<SymbolId> = None;
        let mut props: Vec<FactoryTemplateProp> = Vec::new();
        let mut accessors: Vec<FactoryTemplateAccessor> = Vec::new();

        for (prop_idx, item) in obj.properties.iter().enumerate() {
            match item {
                ObjectPropertyKind::SpreadProperty(sp) => {
                    if base_proto_sym.is_some() {
                        return None;
                    }
                    let Expression::Identifier(id) = crate::infer::cast_inner(&sp.argument) else {
                        return None;
                    };
                    let sym = self.a.aliased(self.sym_of(id)?);
                    if self.module_const(sym).is_none() && self.single_call_iife_const(sym).is_none() {
                        return None;
                    }
                    base_proto_sym = Some(sym);
                }
                ObjectPropertyKind::ObjectProperty(p) => {
                    let key = if let Some(name) = self.key_name(&p.key) {
                        FactoryTemplateKey::Static(name)
                    } else if p.computed
                        && let Some(ke) = p.key.as_expression()
                        && let Some(opt_k) = self.options_member_key(ke, options_sym)
                    {
                        FactoryTemplateKey::OptionsProp(opt_k)
                    } else {
                        return None;
                    };
                    match p.kind {
                        PropertyKind::Get | PropertyKind::Set => {
                            let Expression::FunctionExpression(fe) = p.value.without_parentheses() else {
                                return None;
                            };
                            if fe.body.is_none() || fe.r#async || fe.generator {
                                return None;
                            }
                            accessors.push(FactoryTemplateAccessor {
                                key,
                                is_get: p.kind == PropertyKind::Get,
                                fn_node: fe.node_id(),
                            });
                        }
                        PropertyKind::Init => {
                            let val_inner = crate::infer::cast_inner(&p.value);
                            let val = if let Some(opt_k) = self.options_member_key(val_inner, options_sym) {
                                FactoryTemplateVal::OptionsProp { key: opt_k, default: None }
                            } else if let Expression::LogicalExpression(l) = val_inner
                                && l.operator == LogicalOperator::Coalesce
                                && let Some(opt_k) = self.options_member_key(&l.left, options_sym)
                            {
                                FactoryTemplateVal::OptionsProp {
                                    key: opt_k,
                                    default: Some((prop_idx, l.right.node_id())),
                                }
                            } else if let Expression::FunctionExpression(fe) = val_inner
                                && fe.body.is_some()
                                && !fe.r#async
                                && !fe.generator
                            {
                                FactoryTemplateVal::InlineMethod(fe.node_id())
                            } else {
                                FactoryTemplateVal::Expr {
                                    prop_idx,
                                    node: p.value.node_id(),
                                }
                            };
                            props.push(FactoryTemplateProp { key, val });
                        }
                    }
                }
            }
        }
        Some((base_proto_sym, props, accessors))
    }

    fn constructor_writes_with_params(&mut self, function: NodeId) -> Vec<(Write, Option<usize>)> {
        let graph = self.graph;
        let unit = graph.unit(self.file);
        let Some(local) = unit.local_node_id(function) else {
            return Vec::new();
        };
        let nodes = unit.semantic.nodes();
        let param_syms: Vec<Option<SymbolId>> = match nodes.kind(local) {
            AstKind::Function(f) => f
                .params
                .items
                .iter()
                .map(|p| match &p.pattern {
                    BindingPattern::BindingIdentifier(id) => id.symbol_id.get().map(|s| self.global_sym(s)),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        let mut out: Vec<(Write, Option<usize>)> = Vec::new();
        for (at, node) in nodes.iter_enumerated() {
            let AstKind::AssignmentExpression(a) = node.kind() else { continue };
            if a.operator != AssignmentOperator::Assign {
                continue;
            }
            let is_this = match &a.left {
                AssignmentTarget::StaticMemberExpression(m) => {
                    matches!(m.object, Expression::ThisExpression(_))
                }
                AssignmentTarget::ComputedMemberExpression(m) => {
                    matches!(m.object, Expression::ThisExpression(_))
                }
                _ => false,
            };
            if !is_this {
                continue;
            }
            let owner = nodes
                .ancestor_ids(at)
                .find(|&n| matches!(nodes.kind(n), AstKind::Function(_)));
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
            let param_idx = match crate::infer::cast_inner(&a.right) {
                Expression::Identifier(id) => self
                    .sym_of(id)
                    .and_then(|s| param_syms.iter().position(|ps| *ps == Some(s))),
                _ => None,
            };
            let ty = self
                .checked_lowered(a.right.node_id(), a.right.span())
                .unwrap_or(Ty::Unknown);
            match out.iter_mut().find(|(w, _)| w.name == name) {
                Some((w, pi)) => {
                    w.always |= always;
                    if *pi != param_idx {
                        *pi = None;
                    }
                }
                None => out.push((
                    Write { name, ty, lit: None, span: a.right.span(), always },
                    param_idx,
                )),
            }
        }
        out
    }

    /// Check how `options_sym` is referenced inside `root_node` (in `self.file`):
    /// `used` = whether any reference occurs, `safe` = every reference is solely
    /// `options.<k>` or `options[<static_k>]` with `<k>` in `allowed_keys`.
    fn inspect_options_use(
        &mut self,
        file: FileId,
        root_node: NodeId,
        options_sym: SymbolId,
        allowed_keys: &HashSet<String>,
    ) -> OptionsUse {
        let save_file = self.file;
        self.file = file;
        let graph = self.graph;
        let unit = graph.unit(file);
        let Some(root_local) = unit.local_node_id(root_node) else {
            self.file = save_file;
            return OptionsUse { used: false, safe: false };
        };
        let sym_owner = self
            .graph
            .units
            .iter()
            .enumerate()
            .rev()
            .find(|(_, u)| options_sym.index() >= u.sym_base);
        if sym_owner.is_none_or(|(f, _)| f as FileId != file) {
            self.file = save_file;
            return OptionsUse { used: false, safe: true };
        }
        let local_sym = SymbolId::from_usize(options_sym.index() - unit.sym_base);
        let scoping = unit.semantic.scoping();
        if local_sym.index() >= scoping.symbols_len() {
            self.file = save_file;
            return OptionsUse { used: false, safe: true };
        }
        let nodes = unit.semantic.nodes();
        let mut used = false;
        let mut safe = true;
        let ref_ids: Vec<_> = scoping.get_resolved_reference_ids(local_sym).to_vec();
        for ref_id in ref_ids {
            let ref_node = scoping.get_reference(ref_id).node_id();
            let inside = ref_node == root_local || nodes.ancestor_ids(ref_node).any(|a| a == root_local);
            if !inside {
                continue;
            }
            used = true;
            // Climb through parentheses/casts to see the immediate consumer.
            let mut parent = nodes.parent_id(ref_node);
            while matches!(
                nodes.kind(parent),
                AstKind::ParenthesizedExpression(_)
                    | AstKind::TSAsExpression(_)
                    | AstKind::TSSatisfiesExpression(_)
                    | AstKind::TSNonNullExpression(_)
            ) {
                parent = nodes.parent_id(parent);
            }
            let key_ok = match nodes.kind(parent) {
                AstKind::StaticMemberExpression(m) => {
                    matches!(crate::infer::cast_inner(&m.object), Expression::Identifier(id) if id.reference_id.get() == Some(ref_id))
                        && allowed_keys.contains(m.property.name.as_str())
                }
                AstKind::ComputedMemberExpression(m) => {
                    matches!(crate::infer::cast_inner(&m.object), Expression::Identifier(id) if id.reference_id.get() == Some(ref_id))
                        && self
                            .key_name_of(&m.expression)
                            .is_some_and(|k| allowed_keys.contains(&k))
                }
                _ => false,
            };
            if !key_ok {
                safe = false;
                break;
            }
        }
        self.file = save_file;
        OptionsUse { used, safe }
    }

    fn resolve_site_fn_ty(
        &mut self,
        file: FileId,
        declarator: NodeId,
        site_sym: SymbolId,
        call_node: NodeId,
    ) -> Option<crate::ty::FnTy> {
        if let Some(ty) = self.a.var_ty.get(&site_sym)
            && let Ty::Fn(f) = ty.inner()
        {
            return Some((**f).clone());
        }
        let graph = self.graph;
        let unit = graph.unit(file);
        if let Some(local) = unit.local_node_id(declarator)
            && let AstKind::VariableDeclarator(d) = unit.semantic.nodes().kind(local)
        {
            if let Some(ann) = &d.type_annotation {
                let save = self.file;
                self.file = file;
                let mark = self.error_mark();
                let quiet = std::mem::replace(&mut self.quiet, true);
                let resolved = self.resolve(&ann.type_annotation);
                if self.error_mark() != mark {
                    self.rollback_errors(mark);
                }
                self.quiet = quiet;
                self.file = save;
                if let Ty::Fn(f) = resolved.inner() {
                    return Some((**f).clone());
                }
            }
            if let BindingPattern::BindingIdentifier(id) = &d.id {
                let save = self.file;
                self.file = file;
                let lowered = self.checked_lowered(id.node_id(), id.span);
                self.file = save;
                if let Some(ty) = lowered
                    && let Ty::Fn(f) = ty.inner()
                {
                    return Some((**f).clone());
                }
            }
        }
        let save = self.file;
        self.file = file;
        let span = unit
            .local_node_id(call_node)
            .map(|l| unit.semantic.nodes().kind(l).span())
            .unwrap_or_default();
        let lowered = self.checked_lowered(call_node, span);
        self.file = save;
        if let Some(ty) = lowered
            && let Ty::Fn(f) = ty.inner()
        {
            return Some((**f).clone());
        }
        None
    }

    fn literal_or_const_ty(&mut self, expr: &'a Expression<'a>) -> Option<Ty> {
        let inner = crate::infer::cast_inner(expr);
        if let Some(lit) = super::decl::narrow_literal_ty(inner) {
            return Some(lit);
        }
        if let Expression::Identifier(id) = inner
            && let Some(sym) = self.sym_of(id)
        {
            let target = self.a.aliased(sym);
            if let Some(text) = self.a.const_str.get(&target) {
                return Some(Ty::StrLit(text.clone()));
            }
            if let Some(ty) = self.a.var_ty.get(&target)
                && matches!(ty, Ty::StrLit(_) | Ty::UniqueSym(_) | Ty::BoolLit(_) | Ty::NumSet(_))
            {
                return Some(ty.clone());
            }
        }
        self.checked_literal(expr.node_id(), expr.span())
    }

    fn expr_is_method_fn(&self, expr: &'a Expression<'a>) -> Option<NodeId> {
        match crate::infer::cast_inner(expr) {
            Expression::FunctionExpression(fe) if fe.body.is_some() && !fe.r#async && !fe.generator => {
                Some(fe.node_id())
            }
            Expression::ArrowFunctionExpression(a) if !a.r#async => Some(a.node_id()),
            _ => None,
        }
    }

    fn default_fn_target(&self, file: FileId, node: NodeId) -> Option<(FileId, NodeId, bool)> {
        let unit = self.graph.unit(file);
        let local = unit.local_node_id(node)?;
        match unit.semantic.nodes().kind(local) {
            AstKind::Function(fe) if fe.body.is_some() && !fe.r#async && !fe.generator => {
                Some((file, fe.node_id(), true))
            }
            AstKind::ArrowFunctionExpression(a) if !a.r#async => Some((file, a.node_id(), true)),
            AstKind::IdentifierReference(id) => {
                let lref = id.reference_id.get()?;
                let lsym = unit.semantic.scoping().get_reference(lref).symbol_id()?;
                let sym = self.a.aliased(SymbolId::from_usize(unit.sym_base + lsym.index()));
                let i = sym.index();
                let (tfile, tunit) = self
                    .graph
                    .units
                    .iter()
                    .enumerate()
                    .rev()
                    .find(|(_, u)| i >= u.sym_base)?;
                let tlocal = SymbolId::from_usize(i - tunit.sym_base);
                let tscoping = tunit.semantic.scoping();
                if tlocal.index() >= tscoping.symbols_len()
                    || tscoping.symbol_scope_id(tlocal) != tscoping.root_scope_id()
                {
                    return None;
                }
                let decl = tscoping.symbol_declaration(tlocal);
                match tunit.semantic.nodes().kind(decl) {
                    AstKind::Function(f) if f.body.is_some() && !f.r#async && !f.generator => {
                        Some((tfile as FileId, f.node_id(), false))
                    }
                    AstKind::VariableDeclarator(d) => match crate::infer::cast_inner(d.init.as_ref()?) {
                        Expression::FunctionExpression(f)
                            if f.body.is_some() && !f.r#async && !f.generator =>
                        {
                            Some((tfile as FileId, f.node_id(), false))
                        }
                        Expression::ArrowFunctionExpression(a) if !a.r#async => {
                            Some((tfile as FileId, a.node_id(), false))
                        }
                        _ => None,
                    },
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn fn_has_non_module_captures(&self, file: FileId, fn_node: NodeId) -> bool {
        let unit = self.graph.unit(file);
        let Some(local) = unit.local_node_id(fn_node) else { return true };
        let scoping = unit.semantic.scoping();
        let root_scope = scoping.root_scope_id();
        let (params, body) = match unit.semantic.nodes().kind(local) {
            AstKind::Function(f) => {
                let Some(b) = &f.body else { return true };
                (&f.params, LamBody::Block(b))
            }
            AstKind::ArrowFunctionExpression(a) => {
                let body = match &a.body {
                    ArrowFunctionBody::FunctionBody(b) => LamBody::Block(b),
                    other => match other.as_expression() {
                        Some(e) => LamBody::Expr(e),
                        None => return true,
                    },
                };
                (&a.params, body)
            }
            _ => return true,
        };
        let free = self.free_vars(params, &body);
        for sym in free {
            if sym.index() < unit.sym_base {
                continue;
            }
            let lsym = SymbolId::from_usize(sym.index() - unit.sym_base);
            if lsym.index() < scoping.symbols_len() && scoping.symbol_scope_id(lsym) != root_scope {
                return true;
            }
        }
        false
    }

    fn build_factory_member_sig(
        &mut self,
        class: &str,
        member_name: &str,
        kind: MixinMemberKind,
        file: FileId,
        fn_node: NodeId,
    ) -> Option<(FnSig, Option<Ty>, bool, bool)> {
        let save_file = self.file;
        self.file = file;
        let graph = self.graph;
        let unit = graph.unit(file);
        let local = unit.local_node_id(fn_node)?;
        let (params, ret_ann, span, reads_this, args_use) =
            match unit.semantic.nodes().kind(local) {
                AstKind::Function(f) => {
                    let b = f.body.as_deref()?;
                    let args_use = if super::closure::params_bind_arguments(&f.params) {
                        super::ArgumentsUse::None
                    } else {
                        LamBody::Block(b).arguments_use()
                    };
                    (
                        &f.params,
                        f.return_type.as_deref(),
                        f.span,
                        super::closure::function_reads_receiver(f),
                        args_use,
                    )
                }
                AstKind::ArrowFunctionExpression(a) => {
                    let lam_body = match &a.body {
                        ArrowFunctionBody::FunctionBody(b) => LamBody::Block(b),
                        other => LamBody::Expr(other.as_expression()?),
                    };
                    (
                        &a.params,
                        a.return_type.as_deref(),
                        a.span,
                        super::closure::reads_this(&lam_body),
                        super::ArgumentsUse::None,
                    )
                }
                _ => {
                    self.file = save_file;
                    return None;
                }
            };
        let checked = self.checked_lowered(fn_node, span).and_then(|t| match t.inner() {
            Ty::Fn(f) => Some((**f).clone()),
            _ => None,
        });
        let sym_part = crate::infer::symbolic(member_name);
        let ll_name = match kind {
            MixinMemberKind::Method => format!("@ts.{class}.{sym_part}"),
            MixinMemberKind::Get => format!("@ts.{class}.get${sym_part}"),
            MixinMemberKind::Set => format!("@ts.{class}.set${sym_part}"),
            MixinMemberKind::Field => {
                self.file = save_file;
                return None;
            }
        };
        let mut ptys = Vec::new();
        let mut ast_min = 0usize;
        let mut seen_opt = false;
        for (idx, item) in params.items.iter().enumerate() {
            let pty = if let Some(ann) = &item.type_annotation {
                self.resolve(&ann.type_annotation)
            } else if let Some(ct) = checked.as_ref().and_then(|c| c.params.get(idx)) {
                ct.clone()
            } else if let BindingPattern::BindingIdentifier(pid) = &item.pattern {
                self.checked_lowered(pid.node_id(), pid.span)
                    .unwrap_or(Ty::Unknown)
            } else {
                Ty::Unknown
            };
            let is_opt = item.optional || item.initializer.is_some();
            if is_opt {
                seen_opt = true;
            }
            if !seen_opt {
                ast_min += 1;
            }
            let pty = if is_opt { pty.opt() } else { pty };
            ptys.push(pty);
        }
        let mut has_rest = params.rest.is_some();
        if let Some(rest) = &params.rest {
            let rty = rest
                .type_annotation
                .as_ref()
                .map(|a| self.resolve(&a.type_annotation))
                .or_else(|| checked.as_ref().and_then(|c| c.params.last().cloned()))
                .unwrap_or_else(|| Ty::Array(Arc::new(Ty::Unknown)));
            ptys.push(rty);
        }
        has_rest = super::argument_tail(&mut ptys, has_rest, args_use);
        let mut min_args = match &checked {
            Some(c) if !has_rest => ast_min.min(c.min_args).min(ptys.len()),
            _ => ast_min,
        };
        if !has_rest {
            while min_args > 0
                && params
                    .items
                    .get(min_args - 1)
                    .is_some_and(|it| it.type_annotation.is_none())
                && ptys[min_args - 1].nullish().is_some_and(|n| n.undef)
            {
                min_args -= 1;
            }
        }
        // Mark trailing parameters past `min_args` optional so omitted args are `T | undefined`.
        for p in ptys.iter_mut().skip(min_args) {
            if !has_rest {
                *p = p.clone().opt();
            }
        }
        let explicit_ret = ret_ann.is_some();
        let ctx_ret = checked
            .as_ref()
            .map(|c| c.ret.clone())
            .filter(|t| !matches!(t, Ty::Error));
        let ret = if kind == MixinMemberKind::Set {
            Ty::Void
        } else if let Some(ann) = ret_ann {
            self.resolve(&ann.type_annotation)
        } else if let Some(cr) = &ctx_ret {
            cr.clone()
        } else {
            Ty::Unknown
        };
        let n = ptys.len();
        let sig = FnSig {
            function_kind: crate::ty::FunctionKind::NonConstructor,
            reads_arguments: args_use != super::ArgumentsUse::None,
            arguments_length_only: args_use == super::ArgumentsUse::LengthOnly,
            min_args,
            rest: has_rest,
            is_async: false,
            is_generator: false,
            yields: Ty::Void,
            sent: Ty::Unknown,
            ll_name,
            params: ptys,
            ret,
            param_repr: vec![Repr::F64; n],
            ret_repr: Repr::F64,
            receiver: None,
            properties: None,
            predicate: None,
        };
        self.file = save_file;
        Some((sig, ctx_ret, explicit_ret, reads_this))
    }

    fn specialize_factory_site(
        &mut self,
        cand: FactorySiteCandidate,
        factory: &RecognizedFactory,
        site_counts: &mut HashMap<String, usize>,
    ) {
        let FactorySiteCandidate {
            site_file,
            declarator,
            site_sym,
            call_node,
            arg_obj_node,
            ..
        } = cand;
        self.file = site_file;
        let graph = self.graph;
        let Some(arg_obj_local) = graph.unit(site_file).local_node_id(arg_obj_node) else {
            return;
        };
        let AstKind::ObjectExpression(arg_obj) =
            graph.unit(site_file).semantic.nodes().kind(arg_obj_local)
        else {
            return;
        };

        // Parse every property of `argObj`: reject spreads, accessors, or dynamic keys.
        struct SiteArgProp {
            name: String,
            prop_idx: usize,
            method_fn: Option<NodeId>,
            lit_ty: Option<Ty>,
            checked_ty: Ty,
        }
        let mut arg_props: Vec<SiteArgProp> = Vec::new();
        for (prop_idx, p) in arg_obj.properties.iter().enumerate() {
            let ObjectPropertyKind::ObjectProperty(pr) = p else {
                return;
            };
            if pr.kind != PropertyKind::Init {
                return;
            }
            let Some(name) = self.key_name(&pr.key) else {
                return;
            };
            let method_fn = self.expr_is_method_fn(&pr.value);
            if let Some(mnode) = method_fn
                && self.fn_has_non_module_captures(site_file, mnode)
            {
                return;
            }
            let lit_ty = if method_fn.is_none() {
                self.literal_or_const_ty(&pr.value)
            } else {
                None
            };
            let checked_ty = lit_ty
                .clone()
                .or_else(|| self.checked_lowered(pr.value.node_id(), pr.value.span()))
                .unwrap_or(Ty::Unknown);
            if let Some(existing) = arg_props.iter_mut().find(|ap| ap.name == name) {
                *existing = SiteArgProp {
                    name,
                    prop_idx,
                    method_fn,
                    lit_ty,
                    checked_ty,
                };
            } else {
                arg_props.push(SiteArgProp {
                    name,
                    prop_idx,
                    method_fn,
                    lit_ty,
                    checked_ty,
                });
            }
        }

        // Helper to resolve a `FactoryTemplateKey` against `arg_props`.
        let resolve_key = |key: &FactoryTemplateKey| -> Option<String> {
            match key {
                FactoryTemplateKey::Static(s) => Some(s.clone()),
                FactoryTemplateKey::OptionsProp(k) => {
                    let ap = arg_props.iter().find(|p| p.name == *k)?;
                    match ap.lit_ty.as_ref()? {
                        Ty::StrLit(s) | Ty::UniqueSym(s) => Some(s.clone()),
                        Ty::NumSet(vs) if vs.len() == 1 => Some(vs[0].to_string()),
                        _ => None,
                    }
                }
            }
        };

        // All non-method value keys in `argObj` are eligible for `@@factory_options`.
        let site_value_keys: HashSet<String> = arg_props
            .iter()
            .filter(|p| p.method_fn.is_none())
            .map(|p| p.name.clone())
            .collect();

        // Check `options` usage across all pre-Proto consts, template Exprs, template methods & accessors.
        let mut options_used = false;
        for &(_, pre_decl) in &factory.pre_consts {
            let u = self.inspect_options_use(
                factory.factory_file,
                pre_decl,
                factory.options_sym,
                &site_value_keys,
            );
            if !u.safe {
                return;
            }
            options_used |= u.used;
        }
        for prop in &factory.props {
            if resolve_key(&prop.key).is_none() {
                return;
            }
            match &prop.val {
                FactoryTemplateVal::InlineMethod(fn_node) => {
                    let u = self.inspect_options_use(
                        factory.proto_file,
                        *fn_node,
                        factory.proto_options_sym,
                        &site_value_keys,
                    );
                    if !u.safe {
                        return;
                    }
                    options_used |= u.used;
                }
                FactoryTemplateVal::Expr { node, .. } => {
                    let u = self.inspect_options_use(
                        factory.proto_file,
                        *node,
                        factory.proto_options_sym,
                        &site_value_keys,
                    );
                    if !u.safe {
                        return;
                    }
                    options_used |= u.used;
                }
                FactoryTemplateVal::OptionsProp { key, default } => {
                    if !arg_props.iter().any(|p| p.name == *key)
                        && let Some((_, def_node)) = default
                    {
                        let u = self.inspect_options_use(
                            factory.proto_file,
                            *def_node,
                            factory.proto_options_sym,
                            &site_value_keys,
                        );
                        if !u.safe {
                            return;
                        }
                        options_used |= u.used;
                    }
                }
            }
        }
        for acc in &factory.accessors {
            if resolve_key(&acc.key).is_none() {
                return;
            }
            let u = self.inspect_options_use(
                factory.proto_file,
                acc.fn_node,
                factory.proto_options_sym,
                &site_value_keys,
            );
            if !u.safe {
                return;
            }
            options_used |= u.used;
        }

        // Resolve the site function's declared signature.
        let Some(site_fn_ty) = self.resolve_site_fn_ty(site_file, declarator, site_sym, call_node)
        else {
            return;
        };

        // Mint unique class name `C$k` and dedicated `scope`.
        let idx = site_counts.entry(factory.ctor_name.clone()).or_insert(0);
        let candidate_name = format!("{}${}", factory.ctor_name, *idx);
        *idx += 1;
        let class = self.unique(&candidate_name);
        let scope = self.fresh_scope();

        let mut info = blank_class(class.clone());
        info.instance_proto = None;

        // Build `C$k`'s own fields from `C`'s constructor writes, refining parameter-assigned fields
        // from `site_fn_ty.params`.
        let mut has_absent = false;
        for (w, param_idx) in &factory.ctor_writes {
            has_absent |= !w.always;
            let base = param_idx
                .and_then(|pi| site_fn_ty.params.get(pi))
                .filter(|t| !matches!(t, Ty::Error | Ty::Void))
                .cloned()
                .unwrap_or_else(|| w.ty.clone());
            let ty = if w.always { base } else { base.opt() };
            info.fields.push(Field {
                optional: !w.always,
                name: w.name.clone(),
                ty,
                repr: Repr::F64,
            });
        }
        if has_absent {
            self.a.observed_class_properties.insert(class.clone());
        }

        // Link `proto_parent` if `Proto` spreads `...BaseProto`.
        if let Some(base_sym) = factory.base_proto_sym
            && let Some((pfile, pdecl, pbinding, pinit)) = self
                .module_const(base_sym)
                .or_else(|| self.single_call_iife_const(base_sym))
        {
            let parent_class = self.proto_class(base_sym, pfile, pdecl, pbinding, pinit);
            self.a.proto_parents.insert(class.clone(), parent_class);
        }

        // Build `options_shape` and hidden static field `@@factory_options` if needed.
        let options_shape = if options_used {
            let opt_fields: Vec<Field> = arg_props
                .iter()
                .filter(|p| p.method_fn.is_none())
                .map(|p| Field {
                    optional: false,
                    name: p.name.clone(),
                    ty: p.checked_ty.clone(),
                    repr: Repr::F64,
                })
                .collect();
            let sid = self.intern_shape(opt_fields);
            info.statics.push(Field {
                optional: false,
                name: "@@factory_options".to_string(),
                ty: Ty::Shape(sid),
                repr: Repr::F64,
            });
            info.hidden.insert("@@factory_options".to_string());
            Some(sid)
        } else {
            None
        };

        // Register hidden static fields for pre-`Proto` consts.
        let mut pre_consts: Vec<FactoryPreConst> = Vec::new();
        for (i, &(psym, pdecl)) in factory.pre_consts.iter().enumerate() {
            let static_field = format!("@@factory_pre${i}");
            let pre_ty = self.a.var_ty.get(&psym).cloned().unwrap_or(Ty::Unknown);
            info.statics.push(Field {
                optional: false,
                name: static_field.clone(),
                ty: pre_ty.clone(),
                repr: Repr::F64,
            });
            info.hidden.insert(static_field.clone());
            pre_consts.push(FactoryPreConst {
                sym: psym,
                declarator: pdecl,
                static_field,
                ty: pre_ty,
            });
        }

        // Install `Proto` template properties & `argObj` methods/values onto `C$k`.
        let mut proto_inits: Vec<(String, FactoryProtoSlotInit)> = Vec::new();
        let mut members: Vec<FactorySiteMember> = Vec::new();
        let mut reading_this_ll: Vec<String> = Vec::new();

        for prop in &factory.props {
            let Some(slot_name) = resolve_key(&prop.key) else {
                return;
            };
            match &prop.val {
                FactoryTemplateVal::OptionsProp { key, default } => {
                    if let Some(ap) = arg_props.iter().find(|p| p.name == *key) {
                        if let Some(mnode) = ap.method_fn {
                            let Some((mut sig, ctx_ret, mut explicit_ret, reads_this)) = self
                                .build_factory_member_sig(
                                    &class,
                                    &slot_name,
                                    MixinMemberKind::Method,
                                    site_file,
                                    mnode,
                                )
                            else {
                                return;
                            };
                            if factory.proto_erased && !explicit_ret {
                                sig.ret = Ty::Any;
                                explicit_ret = true;
                            }
                            if reads_this {
                                reading_this_ll.push(sig.ll_name.clone());
                            }
                            info.proto.retain(|f| f.name != slot_name);
                            proto_inits.retain(|(n, _)| n != &slot_name);
                            info.methods.insert(slot_name.clone(), sig);
                            members.retain(|m| !(m.name == slot_name && m.kind == MixinMemberKind::Method));
                            members.push(FactorySiteMember {
                                name: slot_name,
                                kind: MixinMemberKind::Method,
                                file: site_file,
                                node: mnode,
                                from_template: false,
                                ctx_ret,
                                explicit_ret,
                            });
                        } else {
                            let ty = ap.checked_ty.clone();
                            info.methods.remove(&slot_name);
                            members.retain(|m| !(m.name == slot_name && m.kind == MixinMemberKind::Method));
                            info.proto.retain(|f| f.name != slot_name);
                            proto_inits.retain(|(n, _)| n != &slot_name);
                            info.proto.push(Field {
                                optional: false,
                                name: slot_name.clone(),
                                ty,
                                repr: Repr::F64,
                            });
                            proto_inits.push((slot_name, FactoryProtoSlotInit::SiteProp(ap.name.clone())));
                        }
                    } else if let Some((prop_idx, def_node)) = *default {
                        if let Some((df_file, df_node, is_inline)) =
                            self.default_fn_target(factory.proto_file, def_node)
                        {
                            let Some((sig, ctx_ret, explicit_ret, reads_this)) = self
                                .build_factory_member_sig(
                                    &class,
                                    &slot_name,
                                    MixinMemberKind::Method,
                                    df_file,
                                    df_node,
                                )
                            else {
                                return;
                            };
                            if reads_this {
                                reading_this_ll.push(sig.ll_name.clone());
                            }
                            info.proto.retain(|f| f.name != slot_name);
                            proto_inits.retain(|(n, _)| n != &slot_name);
                            info.methods.insert(slot_name.clone(), sig);
                            members.retain(|m| !(m.name == slot_name && m.kind == MixinMemberKind::Method));
                            members.push(FactorySiteMember {
                                name: slot_name,
                                kind: MixinMemberKind::Method,
                                file: df_file,
                                node: df_node,
                                from_template: is_inline,
                                ctx_ret,
                                explicit_ret,
                            });
                        } else {
                            self.file = factory.proto_file;
                            let def_ty = self
                                .checked_lowered(def_node, Span::default())
                                .unwrap_or(Ty::Unknown);
                            self.file = site_file;
                            info.proto.retain(|f| f.name != slot_name);
                            proto_inits.retain(|(n, _)| n != &slot_name);
                            info.proto.push(Field {
                                optional: false,
                                name: slot_name.clone(),
                                ty: def_ty,
                                repr: Repr::F64,
                            });
                            proto_inits.push((
                                slot_name,
                                FactoryProtoSlotInit::TemplateProp {
                                    prop_idx,
                                    nullish_rhs: true,
                                },
                            ));
                        }
                    } else {
                        // Omitted optional `options[k]` with no default -> `undefined` proto slot.
                        info.proto.retain(|f| f.name != slot_name);
                        proto_inits.retain(|(n, _)| n != &slot_name);
                        info.proto.push(Field {
                            optional: false,
                            name: slot_name.clone(),
                            ty: Ty::Undef,
                            repr: Repr::F64,
                        });
                        proto_inits.push((slot_name, FactoryProtoSlotInit::Undef));
                    }
                }
                FactoryTemplateVal::InlineMethod(fn_node) => {
                    let Some((sig, ctx_ret, explicit_ret, reads_this)) = self
                        .build_factory_member_sig(
                            &class,
                            &slot_name,
                            MixinMemberKind::Method,
                            factory.proto_file,
                            *fn_node,
                        )
                    else {
                        return;
                    };
                    if reads_this {
                        reading_this_ll.push(sig.ll_name.clone());
                    }
                    info.proto.retain(|f| f.name != slot_name);
                    proto_inits.retain(|(n, _)| n != &slot_name);
                    info.methods.insert(slot_name.clone(), sig);
                    members.retain(|m| !(m.name == slot_name && m.kind == MixinMemberKind::Method));
                    members.push(FactorySiteMember {
                        name: slot_name,
                        kind: MixinMemberKind::Method,
                        file: factory.proto_file,
                        node: *fn_node,
                        from_template: true,
                        ctx_ret,
                        explicit_ret,
                    });
                }
                FactoryTemplateVal::Expr { prop_idx, node } => {
                    self.file = factory.proto_file;
                    let expr_opt = graph
                        .unit(factory.proto_file)
                        .local_node_id(factory.proto_obj)
                        .and_then(|l| {
                            let AstKind::ObjectExpression(po) =
                                graph.unit(factory.proto_file).semantic.nodes().kind(l)
                            else {
                                return None;
                            };
                            let ObjectPropertyKind::ObjectProperty(pr) = po.properties.get(*prop_idx)?
                            else {
                                return None;
                            };
                            Some(&pr.value)
                        });
                    let slot_ty = expr_opt
                        .and_then(|e| self.literal_or_const_ty(e))
                        .or_else(|| self.checked_lowered(*node, Span::default()))
                        .unwrap_or(Ty::Unknown);
                    self.file = site_file;
                    info.proto.retain(|f| f.name != slot_name);
                    proto_inits.retain(|(n, _)| n != &slot_name);
                    info.proto.push(Field {
                        optional: false,
                        name: slot_name.clone(),
                        ty: slot_ty,
                        repr: Repr::F64,
                    });
                    proto_inits.push((
                        slot_name,
                        FactoryProtoSlotInit::TemplateProp {
                            prop_idx: *prop_idx,
                            nullish_rhs: false,
                        },
                    ));
                }
            }
        }

        // Install template getters/setters (`get [options.prop]() { return this[args] }`).
        for acc in &factory.accessors {
            let Some(acc_name) = resolve_key(&acc.key) else {
                return;
            };
            let kind = if acc.is_get {
                MixinMemberKind::Get
            } else {
                MixinMemberKind::Set
            };
            let Some((sig, ctx_ret, explicit_ret, _)) = self.build_factory_member_sig(
                &class,
                &acc_name,
                kind,
                factory.proto_file,
                acc.fn_node,
            ) else {
                return;
            };
            info.proto.retain(|f| f.name != acc_name);
            proto_inits.retain(|(n, _)| n != &acc_name);
            if acc.is_get {
                info.getters.insert(acc_name.clone(), sig);
            } else {
                info.setters.insert(acc_name.clone(), sig);
            }
            members.retain(|m| !(m.name == acc_name && m.kind == kind));
            members.push(FactorySiteMember {
                name: acc_name,
                kind,
                file: factory.proto_file,
                node: acc.fn_node,
                from_template: true,
                ctx_ret,
                explicit_ret,
            });
        }

        // Register the specialized class.
        self.a.class_order.push(class.clone());
        self.forget_members(&class);
        self.a.classes.insert(class.clone(), info);
        self.a.instantiated.insert(class.clone());
        for ll in reading_this_ll {
            self.a.methods_reading_this.insert(ll);
        }
        // Prevent `eligible_lazy_const_globals` from stubbing this declaration as a
        // `PendingLazyInit` whose `lazy_writes` only tracks `g.<site>` — lowering it
        // in `build_main` into a `lazy_init` chunk ensures `proto`/`static` writes and
        // lifted specialized methods are all visible to `settle_live_witnesses`.
        self.a.local_instances.entry((0, site_sym)).or_default();

        // Ensure `site_sym` has its `Ty::Fn` in `var_ty`.
        let fn_ty_val = Ty::Fn(Arc::new(site_fn_ty.clone()));
        self.a.var_ty.entry(site_sym).or_insert(fn_ty_val);

        let wrapper_fn = format!("ts.factory.{class}");
        let thunk_fn = format!("ts.factory.{class}.thunk");
        let site_props: Vec<(String, usize)> = arg_props
            .iter()
            .filter(|p| p.method_fn.is_none())
            .map(|p| (p.name.clone(), p.prop_idx))
            .collect();

        let site = FactorySite {
            site_sym,
            declarator,
            call: call_node,
            arg_obj: arg_obj_node,
            site_file,
            scope,
            class,
            factory_file: factory.factory_file,
            proto_file: factory.proto_file,
            proto_obj: factory.proto_obj,
            options_sym: factory.options_sym,
            proto_options_sym: factory.proto_options_sym,
            ctor_fn: factory.ctor_fn,
            ctor_runs: factory.ctor_runs,
            site_props,
            options_shape,
            pre_consts,
            proto_inits,
            members,
            wrapper_fn,
            thunk_fn,
            params: site_fn_ty.params,
            min_args: site_fn_ty.min_args,
            rest: site_fn_ty.rest,
            ret_ty: site_fn_ty.ret,
            ret_fn_node: factory.ret_fn_node,
        };
        self.a.factory_site_decls.insert(declarator, site_sym);
        self.a.factory_site_order.push(site_sym);
        self.a.factory_sites.insert(site_sym, site);
    }

    /// Record top-level `const a = b` and `const a = ns.b` chains pointing at
    /// specialized factory sites (e.g. `Effect.succeed` -> `internal.succeed` -> `exitSucceed`).
    fn collect_factory_site_aliases(&mut self) {
        if self.a.factory_sites.is_empty() {
            return;
        }
        let save_file = self.file;
        let files = self.code.clone();
        for _ in 0..8 {
            let mut changed = false;
            for &f in &files {
                self.file = f;
                let body = &self.graph.unit(f).program.body;
                for top in crate::loader::top_level(body) {
                    let Some(Statement::VariableDeclaration(decl)) = top.as_stmt() else {
                        continue;
                    };
                    if decl.kind != VariableDeclarationKind::Const || decl.declare {
                        continue;
                    }
                    for d in &decl.declarations {
                        let BindingPattern::BindingIdentifier(id) = &d.id else { continue };
                        let Some(init) = &d.init else { continue };
                        let Some(sym) = self.binding_sym(id) else { continue };
                        if self.a.factory_sites.contains_key(&sym)
                            || self.a.factory_site_aliases.contains_key(&sym)
                        {
                            continue;
                        }
                        let target = match crate::infer::cast_inner(init) {
                            Expression::Identifier(rid) => self.sym_of(rid).map(|s| self.a.aliased(s)),
                            Expression::StaticMemberExpression(m) => {
                                if let Expression::Identifier(ns) = m.object.without_parentheses()
                                    && let Some(dep_file) = self.namespace_file(ns)
                                    && let Some(e) = self.exports[dep_file as usize].get(m.property.name.as_str())
                                {
                                    e.var.map(|s| self.a.aliased(s))
                                } else {
                                    None
                                }
                            }
                            _ => None,
                        };
                        if let Some(t) = target
                            && self.a.resolve_factory_site(t).is_some()
                        {
                            self.a.factory_site_aliases.insert(sym, t);
                            changed = true;
                        }
                    }
                }
            }
            if !changed {
                break;
            }
        }
        self.file = save_file;
    }

    /// Align `~effect/*` variance-object brand slots inherited from `proto_parent`
    /// on specialized factory-site classes against any target shapes in their return types.
    fn align_factory_site_brands(&mut self) {
        let order = self.a.factory_site_order.clone();
        for site_sym in order {
            let Some(site) = self.a.factory_sites.get(&site_sym).cloned() else {
                continue;
            };
            let Some(parent) = self.a.proto_parents.get(&site.class).cloned() else {
                continue;
            };
            let mut target_shapes: Vec<u32> = Vec::new();
            let collect_shapes = |ty: &Ty, out: &mut Vec<u32>, a: &Analysis| match ty.inner() {
                Ty::Shape(s) | Ty::Iface(s) => out.push(*s),
                Ty::Union(u) => {
                    if let Some(ui) = a.unions.get(*u as usize) {
                        for (_, owner) in &ui.members {
                            if let crate::mir::FieldOwner::Shape(s) = owner {
                                out.push(*s);
                            }
                        }
                    }
                }
                Ty::Sum(s) => {
                    if let Some(si) = a.sums.get(*s as usize) {
                        for m in &si.members {
                            if let Ty::Shape(sh) | Ty::Iface(sh) = m.inner() {
                                out.push(*sh);
                            }
                        }
                    }
                }
                _ => {}
            };
            collect_shapes(&site.ret_ty, &mut target_shapes, &self.a);
            for sid in target_shapes {
                self.align_proto_variance_brands(&site.class, &parent, Some(sid));
            }
        }
    }

    /// Infer types for pre-`Proto` consts and return types for unannotated
    /// specialized factory-site methods/getters before Pass A `typecheck`.
    pub(super) fn infer_factory_site_returns(&mut self) {
        let order = self.a.factory_site_order.clone();
        if order.is_empty() {
            return;
        }
        let save_file = self.file;
        let save_scope = self.scope;
        for site_sym in order {
            let Some(mut site) = self.a.factory_sites.get(&site_sym).cloned() else {
                continue;
            };
            self.scope = site.scope;
            if let Some(opt_sid) = site.options_shape {
                let opt_ty = Ty::Shape(opt_sid);
                self.set_var_ty(site.options_sym, opt_ty.clone());
                if site.proto_options_sym != site.options_sym {
                    self.set_var_ty(site.proto_options_sym, opt_ty);
                }
            }

            // 1. Infer pre-`Proto` const types under `site.scope`.
            let graph = self.graph;
            self.file = site.factory_file;
            let mut updated_pre = false;
            for pre in &mut site.pre_consts {
                let Some(local) = graph.unit(site.factory_file).local_node_id(pre.declarator)
                else {
                    continue;
                };
                let AstKind::VariableDeclarator(d) =
                    graph.unit(site.factory_file).semantic.nodes().kind(local)
                else {
                    continue;
                };
                let Some(init) = &d.init else { continue };
                let quiet = std::mem::replace(&mut self.quiet, true);
                let mark = self.error_mark();
                let got = self.tc_expr(init, None);
                if self.error_mark() != mark {
                    self.rollback_errors(mark);
                }
                self.quiet = quiet;
                if !matches!(got, Ty::Error | Ty::Void) {
                    pre.ty = got.clone();
                    self.set_var_ty(pre.sym, got.clone());
                    if let Some(ci) = self.a.classes.get_mut(&site.class)
                        && let Some(sf) = ci.statics.iter_mut().find(|f| f.name == pre.static_field)
                    {
                        sf.ty = got;
                    }
                    updated_pre = true;
                }
            }
            if updated_pre
                && let Some(stored) = self.a.factory_sites.get_mut(&site_sym)
            {
                stored.pre_consts = site.pre_consts.clone();
            }

            // 2. Infer return types for unannotated methods/getters under `site.scope`.
            for member in &site.members {
                if member.explicit_ret || member.kind == MixinMemberKind::Set {
                    continue;
                }
                let sig = self.a.classes.get(&site.class).and_then(|ci| match member.kind {
                    MixinMemberKind::Method => ci.methods.get(&member.name).cloned(),
                    MixinMemberKind::Get => ci.getters.get(&member.name).cloned(),
                    _ => None,
                });
                let Some(sig) = sig else { continue };
                self.file = member.file;
                let unit = graph.unit(member.file);
                let Some(local) = unit.local_node_id(member.node) else { continue };
                let ctx_hint = (!member.from_template).then_some(member.ctx_ret.as_ref()).flatten();
                let fn_key = match member.kind {
                    MixinMemberKind::Method => FnKey::Method(site.class.clone(), member.name.clone()),
                    MixinMemberKind::Get => {
                        FnKey::Method(site.class.clone(), format!("$get.{}", member.name))
                    }
                    _ => continue,
                };
                let inferred = match unit.semantic.nodes().kind(local) {
                    AstKind::Function(f) => {
                        let Some(body) = &f.body else { continue };
                        self.enter_arguments(sig.arguments_use(), &sig.params, sig.rest, f.span);
                        self.this_sym.push(Ty::Class(site.class.clone()));
                        self.cur_class = Some(site.class.clone());
                        self.bind_params(&f.params, &sig.params);
                        let prev = self.cur_fn.replace(fn_key);
                        let prev_async = std::mem::replace(&mut self.in_async, sig.is_async);
                        let got = self.body_return_ty(
                            member.node,
                            &body.statements,
                            ctx_hint,
                        );
                        self.in_async = prev_async;
                        self.cur_fn = prev;
                        self.cur_class = None;
                        self.this_sym.pop();
                        self.binds_arguments.pop();
                        got
                    }
                    AstKind::ArrowFunctionExpression(a) => {
                        self.this_sym.push(Ty::Class(site.class.clone()));
                        self.cur_class = Some(site.class.clone());
                        self.bind_params(&a.params, &sig.params);
                        let prev = self.cur_fn.replace(fn_key);
                        let prev_async = std::mem::replace(&mut self.in_async, sig.is_async);
                        let got = match &a.body {
                            ArrowFunctionBody::FunctionBody(b) => self.body_return_ty(
                                member.node,
                                &b.statements,
                                ctx_hint,
                            ),
                            other => other.as_expression().map(|e| {
                                let quiet = std::mem::replace(&mut self.quiet, true);
                                let mark = self.error_mark();
                                let t = self.tc_expr(e, ctx_hint);
                                if self.error_mark() != mark {
                                    self.rollback_errors(mark);
                                }
                                self.quiet = quiet;
                                t
                            }),
                        };
                        self.in_async = prev_async;
                        self.cur_fn = prev;
                        self.cur_class = None;
                        self.this_sym.pop();
                        got
                    }
                    _ => continue,
                };
                let settled = match inferred {
                    Some(t) if !matches!(t, Ty::Error) => t,
                    None => match &member.ctx_ret {
                        Some(cr) if super::check::voidable_ret(cr) => cr.clone(),
                        _ => Ty::Void,
                    },
                    _ => continue,
                };
                if let Some(ci) = self.a.classes.get_mut(&site.class) {
                    match member.kind {
                        MixinMemberKind::Method => {
                            if let Some(msig) = ci.methods.get_mut(&member.name) {
                                msig.ret = settled;
                            }
                        }
                        MixinMemberKind::Get => {
                            if let Some(gsig) = ci.getters.get_mut(&member.name) {
                                gsig.ret = settled;
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        self.scope = save_scope;
        self.file = save_file;
    }

    /// Pass-A typecheck for all specialized prototype-factory sites:
    /// types `argObj` value properties, pre-`Proto` consts, `TemplateProp` slots,
    /// constructor body, and every specialized method/getter/setter under `site.scope`
    /// with concrete `this = Ty::Class(site.class)`. Also seeds `repr` fixpoint
    /// queues and triggers `views` / union demotion against `site.ret_ty` and aliases.
    pub(super) fn tc_factory_sites(&mut self) {
        let order = self.a.factory_site_order.clone();
        if order.is_empty() {
            return;
        }
        let save_file = self.file;
        let save_scope = self.scope;
        let aliases_snap: Vec<(SymbolId, SymbolId)> = self
            .a
            .factory_site_aliases
            .iter()
            .map(|(&a, &t)| (a, t))
            .collect();

        let graph = self.graph;
        for site_sym in order {
            let Some(site) = self.a.factory_sites.get(&site_sym).cloned() else {
                continue;
            };
            self.scope = site.scope;

            // 1. Type non-method value properties of `argObj` under `site.scope`.
            self.file = site.site_file;
            if let Some(local) = graph.unit(site.site_file).local_node_id(site.arg_obj)
                && let AstKind::ObjectExpression(arg_obj) =
                    graph.unit(site.site_file).semantic.nodes().kind(local)
            {
                for &(_, prop_idx) in &site.site_props {
                    if let Some(ObjectPropertyKind::ObjectProperty(pr)) = arg_obj.properties.get(prop_idx) {
                        self.tc_expr(&pr.value, None);
                        self.local_instance_arrows
                            .push((site.site_file, site.scope, &pr.value));
                    }
                }
            }

            // 2. Bind `options_sym` / `proto_options_sym` in `scoped_var_ty`.
            if let Some(opt_sid) = site.options_shape {
                let opt_ty = Ty::Shape(opt_sid);
                self.set_var_ty(site.options_sym, opt_ty.clone());
                self.a.scoped_var_repr.insert((site.scope, site.options_sym), Repr::F64);
                if site.proto_options_sym != site.options_sym {
                    self.set_var_ty(site.proto_options_sym, opt_ty);
                    self.a
                        .scoped_var_repr
                        .insert((site.scope, site.proto_options_sym), Repr::F64);
                }
            }

            // 3. Type pre-`Proto` consts under `site.scope`.
            self.file = site.factory_file;
            for pre in &site.pre_consts {
                if let Some(local) = graph.unit(site.factory_file).local_node_id(pre.declarator)
                    && let AstKind::VariableDeclarator(d) =
                        graph.unit(site.factory_file).semantic.nodes().kind(local)
                    && let Some(init) = &d.init
                {
                    let got = self.tc_expr(init, Some(&pre.ty));
                    let ty = if matches!(pre.ty, Ty::Unknown | Ty::Error) && !matches!(got, Ty::Error) {
                        got
                    } else {
                        pre.ty.clone()
                    };
                    self.set_var_ty(pre.sym, ty);
                    self.a.scoped_var_repr.insert((site.scope, pre.sym), Repr::F64);
                    self.local_instance_arrows
                        .push((site.factory_file, site.scope, init));
                }
            }

            // 4. Type any `TemplateProp` proto-slot value expressions under `site.scope`.
            self.file = site.proto_file;
            if let Some(local) = graph.unit(site.proto_file).local_node_id(site.proto_obj)
                && let AstKind::ObjectExpression(proto_obj) =
                    graph.unit(site.proto_file).semantic.nodes().kind(local)
            {
                for (slot_name, init_kind) in &site.proto_inits {
                    let FactoryProtoSlotInit::TemplateProp { prop_idx, nullish_rhs } = init_kind else {
                        continue;
                    };
                    let Some(ObjectPropertyKind::ObjectProperty(pr)) =
                        proto_obj.properties.get(*prop_idx)
                    else {
                        continue;
                    };
                    let expr = if *nullish_rhs {
                        let Expression::LogicalExpression(l) = crate::infer::cast_inner(&pr.value)
                        else {
                            continue;
                        };
                        &l.right
                    } else {
                        &pr.value
                    };
                    let want = self
                        .a
                        .classes
                        .get(&site.class)
                        .and_then(|ci| ci.proto.iter().find(|f| f.name == *slot_name))
                        .map(|f| f.ty.clone());
                    self.tc_expr(expr, want.as_ref());
                    self.local_instance_arrows
                        .push((site.proto_file, site.scope, expr));
                }
            }

            // 5. Type `C`'s constructor body under `site.scope` with `this = Ty::Class(C$k)`.
            if site.ctor_runs {
                self.file = site.factory_file;
                let unit = graph.unit(site.factory_file);
                if let Some(local) = unit.local_node_id(site.ctor_fn)
                    && let AstKind::Function(f) = unit.semantic.nodes().kind(local)
                    && let Some(body) = &f.body
                {
                    let ctor_ll = format!("@ts.{}.ctor", site.class);
                    let n = site.params.len();
                    self.this_sym.push(Ty::Class(site.class.clone()));
                    self.cur_class = Some(site.class.clone());
                    self.bind_params(&f.params, &site.params);
                    let prev = self.cur_fn.replace(FnKey::Ctor(site.class.clone()));
                    let prev_async = std::mem::replace(&mut self.in_async, false);
                    self.tc_seq(&body.statements);
                    self.in_async = prev_async;
                    self.cur_fn = prev;
                    self.cur_class = None;
                    self.this_sym.pop();
                    self.a.lambdas.insert(
                        (site.scope, site.ctor_fn),
                        Lambda {
                            function_kind: crate::ty::FunctionKind::NonConstructor,
                            ll_name: ctor_ll,
                            params: site.params.clone(),
                            param_repr: vec![Repr::F64; n],
                            ret: Ty::Void,
                            ret_repr: Repr::Int,
                            nat_ret: Repr::Int,
                            captures: Vec::new(),
                            captures_this: None,
                            is_async: false,
                            is_generator: false,
                            yields: Ty::Void,
                            sent: Ty::Unknown,
                            rest: site.rest,
                            min_args: site.min_args,
                            reads_arguments: false,
                            arguments_length_only: false,
                            captures_arguments: false,
                            this_param: Some(Ty::Class(site.class.clone())),
                            spread_rest: None,
                        },
                    );
                    self.local_instance_fns
                        .push((site.factory_file, site.scope, f));
                }
            }

            // 6. Type every specialized method / getter / setter with concrete `this = Ty::Class(C$k)`.
            for member in &site.members {
                let sig = self.a.classes.get(&site.class).and_then(|ci| match member.kind {
                    MixinMemberKind::Method => ci.methods.get(&member.name).cloned(),
                    MixinMemberKind::Get => ci.getters.get(&member.name).cloned(),
                    MixinMemberKind::Set => ci.setters.get(&member.name).cloned(),
                    MixinMemberKind::Field => None,
                });
                let Some(sig) = sig else { continue };
                self.file = member.file;
                let unit = graph.unit(member.file);
                let Some(local) = unit.local_node_id(member.node) else { continue };
                let fn_key = match member.kind {
                    MixinMemberKind::Method => FnKey::Method(site.class.clone(), member.name.clone()),
                    MixinMemberKind::Get => {
                        FnKey::Method(site.class.clone(), format!("$get.{}", member.name))
                    }
                    MixinMemberKind::Set => {
                        FnKey::Method(site.class.clone(), format!("$set.{}", member.name))
                    }
                    MixinMemberKind::Field => continue,
                };
                match unit.semantic.nodes().kind(local) {
                    AstKind::Function(f) => {
                        let Some(body) = &f.body else { continue };
                        self.enter_arguments(sig.arguments_use(), &sig.params, sig.rest, f.span);
                        self.this_sym.push(Ty::Class(site.class.clone()));
                        self.cur_class = Some(site.class.clone());
                        self.bind_params(&f.params, &sig.params);
                        let prev = self.cur_fn.replace(fn_key);
                        let prev_yield = self.yield_ty.take();
                        let prev_async = std::mem::replace(&mut self.in_async, sig.is_async);
                        self.tc_seq(&body.statements);
                        self.yield_ty = prev_yield;
                        self.in_async = prev_async;
                        self.cur_fn = prev;
                        self.cur_class = None;
                        self.this_sym.pop();
                        self.binds_arguments.pop();
                        self.a.lambdas.insert(
                            (site.scope, member.node),
                            Lambda {
                                function_kind: sig.function_kind,
                                ll_name: sig.ll_name.clone(),
                                params: sig.params.clone(),
                                param_repr: sig.param_repr.clone(),
                                ret: sig.ret.clone(),
                                ret_repr: sig.ret_repr,
                                nat_ret: sig.ret_repr,
                                captures: Vec::new(),
                                captures_this: None,
                                is_async: sig.is_async,
                                is_generator: sig.is_generator,
                                yields: sig.yields.clone(),
                                sent: sig.sent.clone(),
                                rest: sig.rest,
                                min_args: sig.min_args,
                                reads_arguments: sig.reads_arguments,
                                arguments_length_only: sig.arguments_length_only,
                                captures_arguments: false,
                                this_param: Some(Ty::Class(site.class.clone())),
                                spread_rest: None,
                            },
                        );
                        self.local_instance_fns.push((member.file, site.scope, f));
                    }
                    AstKind::ArrowFunctionExpression(a) => {
                        self.this_sym.push(Ty::Class(site.class.clone()));
                        self.cur_class = Some(site.class.clone());
                        self.bind_params(&a.params, &sig.params);
                        let prev = self.cur_fn.replace(fn_key);
                        let prev_yield = self.yield_ty.take();
                        let prev_async = std::mem::replace(&mut self.in_async, sig.is_async);
                        match &a.body {
                            ArrowFunctionBody::FunctionBody(b) => self.tc_seq(&b.statements),
                            other => {
                                if let Some(e) = other.as_expression() {
                                    let got = self.tc_expr(e, Some(&sig.ret));
                                    if sig.ret != Ty::Void {
                                        self.check(e.span(), &got, &sig.ret);
                                    }
                                }
                            }
                        }
                        self.yield_ty = prev_yield;
                        self.in_async = prev_async;
                        self.cur_fn = prev;
                        self.cur_class = None;
                        self.this_sym.pop();
                        self.a.lambdas.insert(
                            (site.scope, member.node),
                            Lambda {
                                function_kind: sig.function_kind,
                                ll_name: sig.ll_name.clone(),
                                params: sig.params.clone(),
                                param_repr: sig.param_repr.clone(),
                                ret: sig.ret.clone(),
                                ret_repr: sig.ret_repr,
                                nat_ret: sig.ret_repr,
                                captures: Vec::new(),
                                captures_this: None,
                                is_async: sig.is_async,
                                is_generator: sig.is_generator,
                                yields: sig.yields.clone(),
                                sent: sig.sent.clone(),
                                rest: sig.rest,
                                min_args: sig.min_args,
                                reads_arguments: sig.reads_arguments,
                                arguments_length_only: sig.arguments_length_only,
                                captures_arguments: false,
                                this_param: Some(Ty::Class(site.class.clone())),
                                spread_rest: None,
                            },
                        );
                        // Walk the arrow body's expression/statements during repr fixpoint.
                        if let ArrowFunctionBody::FunctionBody(_) = &a.body {
                            // `local_instance_arrows` expects `&Expression`; obtain via parent ObjectProperty.
                            if let Some(p_expr) = self.object_prop_value_expr(member.file, member.node) {
                                self.local_instance_arrows
                                    .push((member.file, site.scope, p_expr));
                            }
                        } else if let Some(e) = a.body.as_expression() {
                            self.local_instance_arrows.push((member.file, site.scope, e));
                        }
                    }
                    _ => {}
                }
            }

            // 7. Register structural views / union demotion (`Exit.Exit`, `Effect.Effect`, `Primitive`)
            //    for `Ty::Class(site.class)` against `site.ret_ty` and any top-level alias return types.
            self.file = site.site_file;
            let cls_ty = Ty::Class(site.class.clone());
            let _ = self.compatible(&cls_ty, &site.ret_ty);
            for &(alias_sym, _) in &aliases_snap {
                if self
                    .a
                    .resolve_factory_site(alias_sym)
                    .is_some_and(|s| s.site_sym == site_sym)
                    && let Some(Ty::Fn(af)) = self.a.var_ty.get(&alias_sym).map(Ty::inner)
                {
                    let aret = af.ret.clone();
                    let _ = self.compatible(&cls_ty, &aret);
                }
            }
        }
        self.scope = save_scope;
        self.file = save_file;
    }

    fn object_prop_value_expr(&self, file: FileId, node: NodeId) -> Option<&'a Expression<'a>> {
        let unit = self.graph.unit(file);
        let local = unit.local_node_id(node)?;
        let nodes = unit.semantic.nodes();
        for anc in nodes.ancestor_ids(local) {
            match nodes.kind(anc) {
                AstKind::ParenthesizedExpression(_)
                | AstKind::TSAsExpression(_)
                | AstKind::TSSatisfiesExpression(_)
                | AstKind::TSNonNullExpression(_) => continue,
                AstKind::ObjectProperty(p) => return Some(&p.value),
                AstKind::VariableDeclarator(d) => return d.init.as_ref(),
                _ => break,
            }
        }
        None
    }
}
