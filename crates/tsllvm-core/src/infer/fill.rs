//! What an empty container turns out to hold, from what is put into it.
//!
//! `const lines = []` says nothing about what it holds and neither does the
//! position it is bound to, so this compiler refuses it and says which. What
//! does say is `lines.push(s)` further down, and in a whole-program compiler
//! every such write is in hand exactly the way a call site is. It is the same
//! idea as inferring a parameter from its calls and it settles in the same
//! rounds, for the same reason: a write's argument cannot be typed until the
//! names around it have types.
//!
//! `tsc` leaves 53 of these in `clap-ts`'s published `dist`, which is what it
//! emits for `const errors: string[] = []` once the annotation is gone.

use std::sync::Arc;
use oxc_ast::AstKind;

use super::*;

/// How many calls deep a value is followed to find what is put into it.
///
/// `parseArgs` builds one `state` and hands it to a helper that hands it on
/// again, so one step is not enough and an unbounded search is not wanted: a
/// chain longer than this keeps the diagnostic it had, which costs nothing
/// because it is the one that was going to be printed.
const CARRY_DEPTH: usize = 8;

/// The three shapes a container with nothing in it comes in. `WeakSet` and
/// `WeakMap` are a `Set` and a `Map` here, as `src/api/weak.rs` explains.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Empty {
    Array,
    Set,
    Map,
    Dict,
}

impl Empty {
    /// The member that puts something into one.
    fn method(self) -> &'static str {
        match self {
            Empty::Array => "push",
            Empty::Set => "add",
            Empty::Map => "set",
            Empty::Dict => "",
        }
    }
}

impl<'a> Infer<'a> {
    /// The container an empty literal turns out to be, from every write to the
    /// binding it is on its way to.
    ///
    /// Every write has to agree. Two that do not are a refusal rather than a
    /// union, for the same reason two call sites that do not are: a union
    /// nobody wrote down is a guess, and the alternative to a divergence is
    /// stopping. Where this answers nothing the literal keeps the message it
    /// has today, which is what keeps the rule additive.
    pub(super) fn filled_with(&mut self, kind: Empty) -> Option<Ty> {
        let (root, field) = self.bound_to.clone()?;
        let targets = self.carried_to(root);
        let method = kind.method();
        // Every node in the file rather than a walk from here: a write may be
        // anywhere a statement is not, `xs.forEach(x => out.push(x))` putting
        // one inside a lambda inside a call. The nodes carry the arena's own
        // lifetime, so what comes back can be typed after the scan.
        let mut args: Vec<&'a Expression<'a>> = Vec::new();
        let mut vals: Vec<&'a Expression<'a>> = Vec::new();
        let mut dict_has_num = false;
        let matches_target = |obj: &Expression<'a>, field: &Option<String>| match (field, obj) {
            (None, Expression::Identifier(id)) => {
                self.sym_of(id).is_some_and(|s| targets.contains(&s))
            }
            (Some(f), Expression::StaticMemberExpression(o)) => {
                o.property.name.as_str() == f
                    && matches!(&o.object, Expression::Identifier(id)
                        if self.sym_of(id).is_some_and(|s| targets.contains(&s)))
            }
            _ => false,
        };
        for node in self.sem().nodes().iter() {
            // `obj[k] = v` / `obj[k] ??= v` / `++obj[k]` turns an unannotated
            // `{}` (or JS lookup object like `{ default: -1 }`) into `Record<string, V>`.
            if kind == Empty::Dict {
                if let AstKind::AssignmentExpression(a) = node.kind()
                    && let AssignmentTarget::ComputedMemberExpression(cm) = &a.left
                    && matches_target(&cm.object, &field)
                {
                    args.push(&a.right);
                } else if let AstKind::UpdateExpression(u) = node.kind()
                    && let SimpleAssignmentTarget::ComputedMemberExpression(cm) = &u.argument
                    && matches_target(&cm.object, &field)
                {
                    dict_has_num = true;
                }
                continue;
            }
            // `out[i] = v` is a write as much as `out.push(v)` is, and is how
            // a list made at its length, `new Array(n)`, is filled.
            if kind == Empty::Array
                && field.is_none()
                && let AstKind::AssignmentExpression(a) = node.kind()
                && a.operator == oxc_syntax::operator::AssignmentOperator::Assign
                && let AssignmentTarget::ComputedMemberExpression(cm) = &a.left
                && let Expression::Identifier(id) = &cm.object
                && self.sym_of(id).is_some_and(|s| targets.contains(&s))
            {
                args.push(&a.right);
                continue;
            }
            let AstKind::CallExpression(c) = node.kind() else { continue };
            let Expression::StaticMemberExpression(m) = &c.callee else { continue };
            if m.property.name.as_str() != method {
                continue;
            }
            // Matched by symbol and not by name, so a `lines` in one function
            // says nothing about a `lines` in another.
            if !matches_target(&m.object, &field) {
                continue;
            }
            if kind == Empty::Array {
                for arg in &c.arguments {
                    if let Some(e) = arg.as_expression() {
                        args.push(e);
                    }
                }
            } else {
                if let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) {
                    args.push(e);
                }
                if let Some(e) = c.arguments.get(1).and_then(|a| a.as_expression()) {
                    vals.push(e);
                }
            }
        }
        // An argument written into `root` (`arr.push([])` / `arr[i] = []`) is
        // not itself being bound to `root`; clearing `bound_to` while typing
        // the write arguments prevents an empty container written into `root`
        // from recursing back into `filled_with` for `root`.
        let saved = self.bound_to.take();
        let one = if kind == Empty::Dict {
            if args.is_empty() && !dict_has_num {
                None
            } else if args.is_empty() && dict_has_num {
                Some(Ty::Num)
            } else {
                let mut found = self.agreed(&args);
                if dict_has_num && found.as_ref().is_some_and(|t| *t != Ty::Num) {
                    found = None;
                }
                // In JS units, heterogeneous writes into a dictionary literal
                // (e.g. `cache[k] = obj; cache[k] = null;` or mixed value shapes)
                // still prove the object is a dictionary rather than an empty `{}`.
                if found.is_none() && self.graph.unit(self.file).program.source_type.is_javascript() {
                    let mut parts = UnionParts::default();
                    let mut any_valid = false;
                    let mut any_missed = false;
                    let quiet = std::mem::replace(&mut self.quiet, true);
                    let prev_fill = std::mem::replace(&mut self.probing_fill, true);
                    for expr in &args {
                        let mark = self.error_mark();
                        let prev_miss = std::mem::replace(&mut self.probing_fill_miss, false);
                        let t = self.tc_expr(expr, None).widen_lits();
                        let missed = std::mem::replace(&mut self.probing_fill_miss, prev_miss);
                        if self.error_mark() != mark || missed {
                            self.rollback_errors(mark);
                            any_missed = true;
                            continue;
                        }
                        if !matches!(t, Ty::Error | Ty::Never | Ty::Void) {
                            any_valid = true;
                            self.collect_member(t, &mut parts);
                        }
                    }
                    self.probing_fill = prev_fill;
                    self.quiet = quiet;
                    if dict_has_num {
                        any_valid = true;
                        self.collect_member(Ty::Num, &mut parts);
                    }
                    found = if any_missed && !any_valid {
                        None
                    } else {
                        Some(if any_valid {
                            let joined = self.assemble_union(Span::default(), parts);
                            if matches!(joined, Ty::Error | Ty::Never) { Ty::Any } else { joined }
                        } else {
                            Ty::Any
                        })
                    };
                }
                found
            }
        } else {
            self.agreed(&args)
        };
        let from_uses = if field.is_none() {
            self.container_from_uses(&targets, kind)
        } else {
            None
        };
        let result = match (kind, one, from_uses) {
            (_, _, Some(t)) => Some(t),
            (Empty::Array, Some(one), _) => Some(Ty::Array(Arc::new(one))),
            (Empty::Set, Some(one), _) => Some(Ty::Set(Arc::new(one))),
            (Empty::Map, Some(one), _) => self.agreed(&vals).map(|v| Ty::Map(Arc::new(one), Arc::new(v))),
            (Empty::Dict, Some(one), _) => Some(Ty::Dict(Arc::new(one))),
            _ => None,
        };
        self.bound_to = saved;
        result
    }

    /// Infer an empty container's element/key/value type from call/new
    /// argument positions or return statements that expect `T[]`,
    /// `Record<string, V>`, `Map<K, V>` / `ReadonlyMap<K, V>`, or `Set<T>`.
    fn container_from_uses(&mut self, targets: &HashSet<SymbolId>, kind: Empty) -> Option<Ty> {
        let mut found: Option<Ty> = None;
        let record = |found: &mut Option<Ty>, ty: &Ty| -> bool {
            let candidate = match (kind, ty.inner()) {
                (Empty::Array, Ty::Array(elem)) => {
                    if matches!(**elem, Ty::Never | Ty::Void) || elem.refused() {
                        return true;
                    }
                    Ty::Array(Arc::clone(elem))
                }
                (Empty::Dict, Ty::Dict(val)) => {
                    if matches!(**val, Ty::Never | Ty::Void) || val.refused() {
                        return true;
                    }
                    Ty::Dict(Arc::clone(val))
                }
                (Empty::Set, Ty::Set(elem)) => {
                    if matches!(**elem, Ty::Never | Ty::Void) || elem.refused() {
                        return true;
                    }
                    Ty::Set(Arc::clone(elem))
                }
                (Empty::Map, Ty::Map(k, v)) => {
                    if matches!(**k, Ty::Never | Ty::Void)
                        || k.refused()
                        || matches!(**v, Ty::Never | Ty::Void)
                        || v.refused()
                    {
                        return true;
                    }
                    Ty::Map(Arc::clone(k), Arc::clone(v))
                }
                _ => return true,
            };
            match found {
                None => {
                    *found = Some(candidate);
                    true
                }
                Some(prev) if *prev == candidate => true,
                Some(_) => false,
            }
        };
        let mut generic_param_anns: Vec<(FileId, Vec<String>, &'a TSType<'a>)> = Vec::new();
        for node in self.sem().nodes().iter() {
            match node.kind() {
                AstKind::NewExpression(n) => {
                    if let Some(cls) = self.class_value(&n.callee)
                        && let Some(ctor) = self.a.classes.get(&cls).and_then(|ci| ci.ctor.as_ref())
                    {
                        for (at, arg) in n.arguments.iter().enumerate() {
                            let Some(Expression::Identifier(id)) = arg.as_expression() else { continue };
                            if !self.sym_of(id).is_some_and(|s| targets.contains(&s)) {
                                continue;
                            }
                            if let Some(pt) = ctor.get(at) && !record(&mut found, pt) {
                                return None;
                            }
                        }
                    }
                }
                AstKind::CallExpression(c) => {
                    for (at, arg) in c.arguments.iter().enumerate() {
                        let Some(Expression::Identifier(id)) = arg.as_expression() else { continue };
                        if !self.sym_of(id).is_some_and(|s| targets.contains(&s)) {
                            continue;
                        }
                        let param_ty = match &c.callee {
                            Expression::Identifier(fn_id) => {
                                if let Some(pt) = self.fn_sig(fn_id.name.as_str()).and_then(|s| s.params.get(at).cloned()) {
                                    Some(pt)
                                } else {
                                    if let Some(g) = self.generic_fns[self.file as usize].get(fn_id.name.as_str())
                                        && let Some(param) = g.decl.params().items.get(at)
                                        && let Some(ann) = &param.type_annotation
                                    {
                                        let pnames = g.params.iter().map(|p| p.name.clone()).collect();
                                        generic_param_anns.push((g.file, pnames, &ann.type_annotation));
                                    }
                                    None
                                }
                            }
                            Expression::StaticMemberExpression(m) => {
                                let prop = m.property.name.as_str();
                                if let Some(Expression::Identifier(obj_id)) = Some(m.object.without_parentheses())
                                    && let Some(sym) = self.sym_of(obj_id)
                                    && let Some(obj_ty) = self.var_ty_of(sym)
                                {
                                    match obj_ty.inner() {
                                        Ty::Class(cls) => self.a.classes.get(cls)
                                            .and_then(|ci| ci.methods.get(prop))
                                            .and_then(|s| s.params.get(at).cloned()),
                                        Ty::Shape(sh) | Ty::Iface(sh) => self.a.shapes.get(*sh as usize)
                                            .and_then(|s| s.field(prop))
                                            .and_then(|(_, f)| match f.ty.inner() {
                                                Ty::Fn(sig) => sig.params.get(at).cloned(),
                                                _ => None,
                                            }),
                                        _ => None,
                                    }
                                } else if let Some(cls) = self.class_value(&m.object) {
                                    self.a.classes.get(&cls)
                                        .and_then(|ci| ci.static_methods.get(prop))
                                        .and_then(|k| self.a.fns.get(k))
                                        .and_then(|s| s.params.get(at).cloned())
                                } else {
                                    None
                                }
                            }
                            _ => None,
                        };
                        if let Some(pt) = param_ty && !record(&mut found, &pt) {
                            return None;
                        }
                    }
                }
                AstKind::ReturnStatement(r) => {
                    if let Some(Expression::Identifier(id)) = r.argument.as_ref().map(|e| e.without_parentheses())
                        && self.sym_of(id).is_some_and(|s| targets.contains(&s))
                        && let Some(ret_ty) = self.cur_fn.as_ref().and_then(|key| match key {
                            FnKey::Free(k) => self.a.fns.get(k).map(|s| &s.ret),
                            FnKey::Method(cls, m) => self.a.classes.get(cls).and_then(|ci| ci.methods.get(m)).map(|s| &s.ret),
                            _ => None,
                        })
                        && !record(&mut found, ret_ty)
                    {
                        return None;
                    }
                }
                _ => {}
            }
        }
        for (g_file, pnames, ann) in generic_param_anns {
            let save_file = std::mem::replace(&mut self.file, g_file);
            let scope: HashMap<String, Ty> = pnames.into_iter().map(|n| (n, Ty::Unknown)).collect();
            self.type_params.push(scope);
            let quiet = std::mem::replace(&mut self.quiet, true);
            let mark = self.error_mark();
            let pt = self.resolve(ann);
            let failed = self.error_mark() != mark;
            if failed {
                self.rollback_errors(mark);
            }
            self.quiet = quiet;
            self.type_params.pop();
            self.file = save_file;
            if !failed && !record(&mut found, &pt) {
                return None;
            }
        }
        found
    }

    /// The binding, and every parameter the value is handed to.
    ///
    /// `const state = { warnings: [] }` is filled by `state.warnings.push(m)`
    /// written inside `applyFlagOnly(spec, negated, state)`, where `state` is a
    /// parameter and therefore a different symbol. Nothing attributes that
    /// write back without following the value, and following it is exact
    /// rather than a guess: the call says which parameter the value became,
    /// and this compiler has every call.
    ///
    /// Not an alias analysis. A value that reaches a field, a container or a
    /// closure on the way is not followed, and a write through one of those is
    /// simply not seen, which is a refusal rather than a wrong answer.
    fn carried_to(&self, root: SymbolId) -> HashSet<SymbolId> {
        let mut targets: HashSet<SymbolId> = HashSet::default();
        targets.insert(root);
        for _ in 0..CARRY_DEPTH {
            let mut added = false;
            for node in self.sem().nodes().iter() {
                match node.kind() {
                    AstKind::CallExpression(c) => {
                        let Expression::Identifier(callee) = &c.callee else { continue };
                        for (at, arg) in c.arguments.iter().enumerate() {
                            let Some(Expression::Identifier(id)) = arg.as_expression() else { continue };
                            if !self.sym_of(id).is_some_and(|s| targets.contains(&s)) {
                                continue;
                            }
                            if let Some(p) = self.param_sym(callee.name.as_str(), at) {
                                added |= targets.insert(p);
                            }
                        }
                    }
                    AstKind::VariableDeclarator(d) => {
                        let BindingPattern::BindingIdentifier(bid) = &d.id else { continue };
                        let Some(init) = &d.init else { continue };
                        let Some(bsym) = self.binding_sym(bid) else { continue };
                        let refers = |e: &Expression<'a>| -> bool {
                            matches!(e.without_parentheses(), Expression::Identifier(id) if self.sym_of(id).is_some_and(|s| targets.contains(&s)))
                        };
                        let carries = match init.without_parentheses() {
                            e if refers(e) => true,
                            Expression::ConditionalExpression(ce) => refers(&ce.consequent) || refers(&ce.alternate),
                            Expression::LogicalExpression(le) => refers(&le.left) || refers(&le.right),
                            _ => false,
                        };
                        if carries {
                            added |= targets.insert(bsym);
                        }
                    }
                    _ => {}
                }
            }
            if !added {
                break;
            }
        }
        targets
    }

    /// The binding one plain function's parameter makes, where the name a call
    /// wrote is one.
    fn param_sym(&self, callee: &str, at: usize) -> Option<SymbolId> {
        let key = self.fn_key(callee)?;
        let (f, file) = self.plain_fns.get(key)?;
        let p = f.params.items.get(at)?;
        let BindingPattern::BindingIdentifier(id) = &p.pattern else { return None };
        let s = id.symbol_id.get()?;
        Some(SymbolId::from_usize(s.index() + self.graph.unit(*file).sym_base))
    }

    /// The one type every write passed, or nothing where two disagreed.
    fn agreed(&mut self, es: &[&'a Expression<'a>]) -> Option<Ty> {
        let mut out: Option<Ty> = None;
        for e in es {
            // `never` is a `throw` and what a call that has not settled
            // answers; `void` is a function that answers nothing; the recovery
            // type is a construct already refused. None of the three describes
            // a value, so a container filled only with those is refused rather
            // than given one of them to hold. Also discard out-of-scope errors
            // (e.g. a local inside a callback or helper not yet bound in this
            // pass), which otherwise recover as `number` and poison the container.
            let mark = self.error_mark();
            let prev_fill = std::mem::replace(&mut self.probing_fill, true);
            let prev_miss = std::mem::replace(&mut self.probing_fill_miss, false);
            let t = self.tc_expr(e, None).widen_lits();
            let missed = std::mem::replace(&mut self.probing_fill_miss, prev_miss);
            self.probing_fill = prev_fill;
            let t = if self.error_mark() != mark || missed {
                self.rollback_errors(mark);
                let ct = self.checked_lowered(e.node_id(), e.span())?;
                ct.widen_lits()
            } else {
                t
            };
            if matches!(t, Ty::Never | Ty::Void) || t.refused() {
                return None;
            }
            match &out {
                None => out = Some(t),
                Some(prev) if *prev == t => {}
                Some(_) => return None,
            }
        }
        out
    }

    /// What this empty container settled on, where a round settled one.
    ///
    /// Answered once per node and remembered, because the layout the object
    /// literal around it interns has to be the same one the checking pass
    /// sees.
    pub(super) fn settled_container(&mut self, node: NodeId, kind: Empty) -> Option<Ty> {
        if (self.probing || self.scope == 0)
            && let Some(t) = self.container.get(&node)
        {
            return Some(t.clone());
        }
        if !self.probing && !matches!(kind, Empty::Map | Empty::Set) {
            return None;
        }
        let t = self.filled_with(kind)?;
        if self.probing || self.scope == 0 {
            self.container.insert(node, t.clone());
        }
        Some(t)
    }

    /// Whether this file writes a container with nothing in it.
    ///
    /// The rounds are needed for that as well as for a parameter with no type,
    /// and a program with neither must not pay for them, so this is asked once
    /// per file while the declarations are being collected.
    pub(super) fn has_empty(&self) -> bool {
        let is_js = self.graph.unit(self.file).program.source_type.is_javascript();
        self.sem().nodes().iter().any(|node| match node.kind() {
            AstKind::ArrayExpression(a) => a.elements.is_empty(),
            AstKind::ObjectExpression(_) => is_js,
            AstKind::NewExpression(n) => {
                let Expression::Identifier(id) = &n.callee else { return false };
                n.type_arguments.is_none()
                    && n.arguments.is_empty()
                    && matches!(id.name.as_str(), "Set" | "Map" | "WeakSet" | "WeakMap")
            }
            AstKind::CallExpression(c) => is_object_create_null_call(c),
            _ => false,
        })
    }
}

fn is_object_create_null_call(c: &CallExpression<'_>) -> bool {
    let Expression::StaticMemberExpression(m) = c.callee.without_parentheses() else {
        return false;
    };
    let Expression::Identifier(o) = m.object.without_parentheses() else {
        return false;
    };
    if o.name != "Object" || m.property.name != "create" {
        return false;
    }
    let first_null = c
        .arguments
        .first()
        .and_then(|a| a.as_expression())
        .is_some_and(|e| matches!(e.without_parentheses(), Expression::NullLiteral(_)));
    if !first_null {
        return false;
    }
    match c.arguments.len() {
        1 => true,
        2 => c.arguments[1].as_expression().is_some_and(|e| {
            matches!(
                e.without_parentheses(),
                Expression::Identifier(id) if id.name == "undefined"
            ) || matches!(
                e.without_parentheses(),
                Expression::UnaryExpression(u) if u.operator == UnaryOperator::Void
            )
        }),
        _ => false,
    }
}
