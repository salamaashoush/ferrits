//! Which layouts keep the order their values' properties were defined in as a
//! list of each value's own, which `Shape::ordered` is.
//!
//! A layout's order is decided while compiling wherever a value of it is made
//! whole by a literal: the literal's order is the value's. Four things make
//! it a fact of the run instead. A property that may be absent is written
//! after the literal, and goes to the end; `delete` takes one out, and it goes
//! to the end when it comes back; a spread's source may or may not have a
//! property a later entry writes, which decides where that entry lands; and
//! an object read out of a record or a JSON document has the document's
//! order. Each is found here after checking, from the syntax and the types
//! checking recorded, and a layout copied out of one that keeps a list keeps
//! one too.
//!
//! The last of the four is also what makes a layout `Shape::open`: a value
//! read out of a document may hold properties its type does not declare,
//! which node keeps, so a layout one is read at has a slot for the record of
//! them, and so does every layout a copy of such a value is made at.

use super::*;
use oxc_ast::AstKind;

impl<'a> Infer<'a> {
    pub(super) fn settle_key_logs(&mut self) {
        let mut types: HashMap<NodeId, Vec<Ty>> = HashMap::default();
        for (node, t) in &self.a.ty {
            types.entry(*node).or_default().push(t.clone());
        }
        for ((_, node), t) in &self.a.scoped_ty {
            types.entry(*node).or_default().push(t.clone());
        }
        let mut marks: Vec<u32> = std::mem::take(&mut self.removable);
        // The record a `String` object's properties live in is made empty
        // and written one property at a time, which is the order node keeps.
        marks.extend(self.a.string_props);
        // The layouts a value may come into with more than its type
        // declares, which are the ones that keep it: what a read builds,
        // and what a value of no declared properties is spread into.
        let mut opens: Vec<u32> = Vec::new();
        let mut edges = std::mem::take(&mut self.order_edges);
        for f in self.code.clone() {
            self.file = f;
            for node in self.sem().nodes().iter() {
                self.key_log_node(node.kind(), &types, &mut marks, &mut edges, &mut opens);
            }
        }
        for t in std::mem::take(&mut *self.order_reads.borrow_mut()) {
            self.read_layouts(&t, &mut opens, &mut Vec::new());
        }
        // Any function boxed into `unknown` (`self.a.described`) may be called
        // through `ts.fn.to_erased`, which reads each parameter out of `unknown`:
        // its parameter layouts must stay `open` so excess properties (e.g.
        // `Context.Reference = Service as any` passing `{ defaultValue }` through
        // `Service`'s `{ fiberCached?: boolean }`) are preserved rather than stripped.
        for d in self.a.described.clone() {
            if let Ty::Fn(sig) = d.inner() {
                for p in &sig.params {
                    self.read_layouts(p, &mut opens, &mut Vec::new());
                }
            }
        }
        // And a layout asserted to another, whose members past its own are
        // read out of what it keeps.
        opens.extend(self.asserted_views.borrow().iter().map(|(asserted, _)| *asserted));
        self.a.asserted_views = self.asserted_views.borrow().clone();
        self.a.asserted_views.sort_unstable();
        self.a.asserted_views.dedup();
        marks.extend(opens.iter().copied());
        // A write through a slot of one layout lands on whichever wider
        // layout the prefix rule let into it, so that one keeps a list too.
        for i in marks.clone() {
            marks.extend(self.a.widened.get(&i).iter().flat_map(|v| v.iter()).copied());
        }
        let tuples: HashSet<u32> = self.a.tuple_shape.values().copied().collect();
        let eligible = |a: &Analysis, i: u32| !tuples.contains(&i) && a.shapes.get(i as usize).is_some_and(|s| !s.iface);
        // A layout the runtime builds is allocated in C at the size of its
        // fields, so neither it nor a layout that is the same bytes under
        // another index has anywhere to keep a record.
        let fixed = |a: &Analysis, i: u32| {
            let runtime = |t: u32| {
                a.shapes.get(t as usize).is_some_and(|s| s.null_proto || s.name.as_deref().is_some_and(|n| n.starts_with("@rec ")))
            };
            runtime(i) || a.layout_twins.get(i as usize).is_some_and(|twins| twins.iter().any(|&t| runtime(t)))
        };
        let opens_to = |a: &Analysis, i: u32| eligible(a, i) && !fixed(a, i);
        for i in marks {
            if eligible(&self.a, i) {
                self.a.shapes[i as usize].ordered = true;
            }
        }
        for i in opens {
            if opens_to(&self.a, i) {
                self.a.shapes[i as usize].open = true;
            }
        }
        // A copy keeps a list where its source does, and a source whose
        // values were made in more than one order is given one where its copy
        // keeps a list, so a spread hands over a list or a single order and
        // never a choice between orders only the source's word knows.
        loop {
            let mut changed = false;
            for &(source, copy) in &edges {
                if !eligible(&self.a, source) || !eligible(&self.a, copy) {
                    continue;
                }
                let (from, to) = (&self.a.shapes[source as usize], &self.a.shapes[copy as usize]);
                if from.ordered && !to.ordered {
                    self.a.shapes[copy as usize].ordered = true;
                    changed = true;
                } else if to.ordered && !from.ordered && from.key_orders.len() > 1 {
                    self.a.shapes[source as usize].ordered = true;
                    changed = true;
                }
                // A copy has every property its source has, the ones the
                // source's type does not declare with the rest.
                if self.a.shapes[source as usize].open && !self.a.shapes[copy as usize].open && opens_to(&self.a, copy) {
                    let to = &mut self.a.shapes[copy as usize];
                    to.open = true;
                    to.ordered = true;
                    changed = true;
                }
            }
            // A slot of a narrower layout may hold a value of a wider one by
            // the prefix rule, and a copy made through the slot is a copy of
            // that value, so the slot's own layout is where the copy's
            // target learns it may be handed more than was declared.
            let unique_twins: Vec<std::sync::Arc<[u32]>> = self
                .a
                .layout_twins
                .iter()
                .enumerate()
                .filter(|(i, g)| g.len() > 1 && g.first() == Some(&(*i as u32)))
                .map(|(_, g)| std::sync::Arc::clone(g))
                .collect();
            let widened_entries: Vec<(u32, std::sync::Arc<[u32]>)> = self
                .a
                .widened
                .iter()
                .map(|(&k, v)| (k, std::sync::Arc::clone(v)))
                .collect();
            for (narrow, wides) in widened_entries {
                if self.a.shapes[narrow as usize].open || !opens_to(&self.a, narrow) {
                    continue;
                }
                if wides.iter().any(|&w| self.a.shapes[w as usize].open) {
                    let to = &mut self.a.shapes[narrow as usize];
                    to.open = true;
                    to.ordered = true;
                    changed = true;
                }
            }
            // Twins are one layout in memory, a value of either moved into a
            // slot of the other with no conversion and released as the
            // slot's, so a list on one of them is a list on all of them.
            for group in unique_twins {
                if !group.iter().any(|&i| eligible(&self.a, i) && self.a.shapes[i as usize].ordered) {
                    continue;
                }
                let open = group.iter().any(|&i| self.a.shapes[i as usize].open);
                for &i in group.iter() {
                    if eligible(&self.a, i) && !self.a.shapes[i as usize].ordered {
                        self.a.shapes[i as usize].ordered = true;
                        changed = true;
                    }
                    if open && opens_to(&self.a, i) && !self.a.shapes[i as usize].open {
                        self.a.shapes[i as usize].open = true;
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }
        for i in 0..self.a.shapes.len() {
            let sh = &self.a.shapes[i];
            if sh.ordered && sh.fields.len() > 255 {
                let name = self.a.show(&Ty::Shape(i as u32)).to_string();
                self.err(
                    Span::default(),
                    format!(
                        "`{name}` has {} properties and its values define them in an order only the \
                         run knows; the order is kept a byte a property, which reaches 255",
                        sh.fields.len()
                    ),
                );
            }
        }
    }

    fn key_log_node(
        &self,
        kind: AstKind<'a>,
        types: &HashMap<NodeId, Vec<Ty>>,
        marks: &mut Vec<u32>,
        edges: &mut Vec<(u32, u32)>,
        opens: &mut Vec<u32>,
    ) {
        let mut writes: Vec<(NodeId, Option<String>)> = Vec::new();
        match kind {
            AstKind::AssignmentExpression(a) => target_writes(&a.left, &mut writes),
            AstKind::UpdateExpression(u) => match &u.argument {
                SimpleAssignmentTarget::StaticMemberExpression(m) => {
                    writes.push((m.object.node_id(), Some(m.property.name.to_string())));
                }
                SimpleAssignmentTarget::ComputedMemberExpression(m) => {
                    writes.push((m.object.node_id(), literal_key(&m.expression)));
                }
                _ => {}
            },
            AstKind::ForInStatement(s) => {
                if let Some(t) = s.left.as_assignment_target() {
                    target_writes(t, &mut writes);
                }
            }
            AstKind::ForOfStatement(s) => {
                if let Some(t) = s.left.as_assignment_target() {
                    target_writes(t, &mut writes);
                }
            }
            AstKind::UnaryExpression(u) if u.operator == UnaryOperator::Delete => match u.argument.without_parentheses() {
                Expression::StaticMemberExpression(m) => {
                    writes.push((m.object.node_id(), Some(m.property.name.to_string())));
                }
                Expression::ComputedMemberExpression(m) => {
                    writes.push((m.object.node_id(), literal_key(&m.expression)));
                }
                _ => {}
            },
            AstKind::CallExpression(c) => self.key_log_call(c, types, marks, edges, opens, &mut writes),
            AstKind::ObjectExpression(o) => self.key_log_literal(o, types, marks, edges, opens),
            _ => {}
        }
        for (object, name) in writes {
            for t in types.get(&object).into_iter().flatten() {
                for s in self.layouts_of(t) {
                    let fields = &self.a.shapes[s as usize].fields;
                    let optional = match &name {
                        Some(name) => fields.iter().any(|f| &f.name == name && f.may_be_absent()),
                        None => fields.iter().any(Field::may_be_absent),
                    };
                    if optional {
                        marks.push(s);
                    }
                    // A write through a view lands on whichever value is
                    // behind it, and one made at a layout without the member
                    // keeps it with what it has past its type.
                    let named: Vec<&str> = match &name {
                        Some(name) => vec![name.as_str()],
                        None => fields.iter().map(|f| f.name.as_str()).collect(),
                    };
                    for from in self.behind(s) {
                        let layout = &self.a.shapes[from as usize];
                        if named.iter().any(|n| layout.field(n).is_none() && layout.accessed(n).is_none()) {
                            opens.push(from);
                        }
                    }
                }
            }
        }
    }

    /// `Object.assign`, which writes each source's properties into the
    /// target or into a new object, and the reflective writes and deletes,
    /// which are `o.k = v` and `delete o.k` spelled as calls.
    fn key_log_call(
        &self,
        c: &CallExpression<'a>,
        types: &HashMap<NodeId, Vec<Ty>>,
        marks: &mut Vec<u32>,
        edges: &mut Vec<(u32, u32)>,
        opens: &mut Vec<u32>,
        writes: &mut Vec<(NodeId, Option<String>)>,
    ) {
        let Expression::StaticMemberExpression(callee) = c.callee.without_parentheses() else { return };
        let Expression::Identifier(owner) = &callee.object else { return };
        let args: Vec<&Expression<'a>> = c.arguments.iter().filter_map(|a| a.as_expression()).collect();
        match (owner.name.as_str(), callee.property.name.as_str()) {
            ("Reflect", "deleteProperty" | "set" | "defineProperty") | ("Object", "defineProperty") => {
                if let [object, key, ..] = args.as_slice() {
                    writes.push((object.node_id(), literal_key(key)));
                }
            }
            ("Object", "assign") => {
                let results: Vec<u32> =
                    types.get(&c.node_id()).into_iter().flatten().flat_map(|t| self.layouts_of(t)).collect();
                // A view source may carry properties beyond its declared type,
                // so the merged result layout needs an overflow store, mirroring
                // a spread of a view in `key_log_literal`.
                let view_source = args.iter().skip(1).any(|arg| {
                    types.get(&arg.node_id()).into_iter().flatten().any(|t| match t.inner() {
                        Ty::Iface(_) => true,
                        Ty::Shape(i) => self.viewed.borrow().contains(i),
                        _ => false,
                    })
                });
                if view_source {
                    opens.extend(results.iter().copied());
                }
                let mut earlier: Vec<u32> = Vec::new();
                for (at, arg) in args.iter().enumerate() {
                    let sources: Vec<u32> =
                        types.get(&arg.node_id()).into_iter().flatten().flat_map(|t| self.layouts_of(t)).collect();
                    for &s in &sources {
                        for &r in &results {
                            if r != s {
                                edges.push((s, r));
                            }
                        }
                        // A new object made from a value of a layout made in
                        // more than one order has the source's, which only
                        // the source knows.
                        if self.a.shapes[s as usize].key_orders.len() > 1 && !results.contains(&s) {
                            marks.extend(results.iter().copied());
                        }
                        if at == 0 {
                            continue;
                        }
                        for f in &self.a.shapes[s as usize].fields {
                            let optional_in = |i: u32| {
                                self.a.shapes[i as usize].fields.iter().any(|g| g.name == f.name && g.may_be_absent())
                            };
                            if results.iter().any(|&r| optional_in(r)) || earlier.iter().any(|&e| optional_in(e)) {
                                marks.extend(results.iter().copied());
                            }
                        }
                    }
                    earlier.extend(sources);
                }
                // Into an object that is not new, a property its type does
                // not declare is kept with the ones past its type, by every
                // layout that may be the value the target's type stands for.
                if let Some((target, rest)) = args.split_first()
                    && !matches!(target.without_parentheses(), Expression::ObjectExpression(_))
                {
                    let targets: Vec<u32> =
                        types.get(&target.node_id()).into_iter().flatten().flat_map(|t| self.layouts_of(t)).collect();
                    let brought = rest.iter().any(|arg| {
                        types.get(&arg.node_id()).into_iter().flatten().flat_map(|t| self.layouts_of(t)).any(|s| {
                            self.a.shapes[s as usize].fields.iter().any(|f| {
                                targets.iter().any(|&t| self.a.shapes[t as usize].field(&f.name).is_none())
                            })
                        })
                    });
                    if brought {
                        for &t in &targets {
                            opens.push(t);
                            opens.extend(self.behind(t));
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// The layouts a value read through `view` may have been made at: each
    /// one the relation put behind it, and each that has every member it
    /// names, which is what a value needs to be read through it at all.
    fn behind(&self, view: u32) -> Vec<u32> {
        let names: Vec<&str> = self.a.shapes[view as usize].fields.iter().map(|f| f.name.as_str()).collect();
        let recorded = self.asserted_views.borrow().iter().copied().chain(self.a.view_sources.read().unwrap().iter().copied())
            .filter(|(_, to)| *to == view)
            .map(|(from, _)| from)
            .collect::<Vec<_>>();
        let fitting = (0..self.a.shapes.len() as u32).filter(|&x| {
            let layout = &self.a.shapes[x as usize];
            x != view && !names.is_empty() && names.iter().all(|name| layout.field(name).is_some() || layout.accessed(name).is_some())
        });
        recorded.into_iter().chain(fitting).collect()
    }

    /// A literal with a spread. The copy's order is the source's with the
    /// literal's own entries around it, which is decided while compiling
    /// unless a later entry names a property the source may not have: that
    /// one lands where the source had it, or at the end.
    fn key_log_literal(
        &self,
        o: &ObjectExpression<'a>,
        types: &HashMap<NodeId, Vec<Ty>>,
        marks: &mut Vec<u32>,
        edges: &mut Vec<(u32, u32)>,
        opens: &mut Vec<u32>,
    ) {
        if !o.properties.iter().any(|p| matches!(p, ObjectPropertyKind::SpreadProperty(_))) {
            return;
        }
        let targets: Vec<u32> =
            types.get(&o.node_id()).into_iter().flatten().flat_map(|t| self.layouts_of(t)).collect();
        if targets.is_empty() {
            return;
        }
        // A value whose properties only the run knows hands over every one
        // it has, in its own order.
        // So does a view: its type names some of the object's properties and
        // says nothing of the rest. One that may not be there is copied a
        // declared member at a time, which a layout keeping its own order has
        // no step for.
        let dynamic = o.properties.iter().any(|p| {
            matches!(p, ObjectPropertyKind::SpreadProperty(sp)
                if self.a.dynamic_spreads.contains(&sp.argument.node_id())
                    || !self.a.conditional_spreads.contains(&sp.argument.node_id())
                        && types.get(&sp.argument.node_id()).into_iter().flatten().any(|t| match t.inner() {
                        Ty::Iface(_) => true,
                        Ty::Shape(i) => self.viewed.borrow().contains(i),
                        _ => false,
                    }))
        });
        if dynamic {
            opens.extend(targets.iter().copied());
        }
        // What each entry writes: its sources' layouts, and the names.
        let entries: Vec<(Vec<u32>, Vec<String>)> = o
            .properties
            .iter()
            .map(|p| match p {
                ObjectPropertyKind::SpreadProperty(sp) => {
                    let mut layouts = Vec::new();
                    let mut names = Vec::new();
                    for t in types.get(&sp.argument.node_id()).into_iter().flatten() {
                        layouts.extend(self.layouts_of(t));
                        // A view an assertion made spreads the object it
                        // is a view of.
                        if let Ty::Shape(view) | Ty::Iface(view) = t.inner() {
                            layouts.extend(self.asserted_views.borrow().iter().filter(|(_, v)| v == view).map(|(asserted, _)| *asserted));
                        }
                        if let Some(fields) = self.a.enumerable_fields(t.inner()) {
                            names.extend(fields.into_iter().map(|f| f.name));
                        }
                    }
                    (layouts, names)
                }
                ObjectPropertyKind::ObjectProperty(p) => (Vec::new(), field_name(&p.key).into_iter().collect()),
            })
            .collect();
        for (at, (sources, _)) in entries.iter().enumerate() {
            for &s in sources {
                for &t in &targets {
                    if s != t {
                        edges.push((s, t));
                    }
                }
                let fields = &self.a.shapes[s as usize].fields;
                let moves = entries[at + 1..].iter().flat_map(|(_, names)| names).any(|n| {
                    fields.iter().any(|f| &f.name == n && f.may_be_absent())
                });
                if moves {
                    marks.extend(targets.iter().copied());
                }
            }
        }
    }

    /// The layouts a value of this type may be, where it is an object.
    fn layouts_of(&self, t: &Ty) -> Vec<u32> {
        match t.inner() {
            Ty::Shape(i) => vec![*i],
            Ty::Union(u) => self.a.unions[*u as usize]
                .members
                .iter()
                .filter_map(|(_, o)| match o {
                    crate::mir::FieldOwner::Shape(i) => Some(*i),
                    _ => None,
                })
                .collect(),
            Ty::Sum(u) => self.a.sums[*u as usize]
                .members
                .iter()
                .filter_map(|m| match m.inner() {
                    Ty::Shape(i) => Some(*i),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Every layout a read of an `unknown` at this type builds.
    fn read_layouts(&self, t: &Ty, marks: &mut Vec<u32>, seen: &mut Vec<u32>) {
        match t.inner() {
            Ty::Shape(i) => {
                if seen.contains(i) {
                    return;
                }
                seen.push(*i);
                marks.push(*i);
                for f in self.a.shapes[*i as usize].fields.clone() {
                    self.read_layouts(&f.ty, marks, seen);
                }
            }
            Ty::Array(e) | Ty::Dict(e) => self.read_layouts(e, marks, seen),
            Ty::Tuple(items) => {
                for item in items.iter() {
                    self.read_layouts(item, marks, seen);
                }
            }
            Ty::Union(_) | Ty::Sum(_) => {
                for i in self.layouts_of(t) {
                    self.read_layouts(&Ty::Shape(i), marks, seen);
                }
            }
            Ty::Fn(sig) => {
                for p in &sig.params {
                    self.read_layouts(p, marks, seen);
                }
                self.read_layouts(&sig.ret, marks, seen);
            }
            _ => {}
        }
    }
}

/// The objects an assignment writes a property of, and the property where a
/// name says which.
fn target_writes(t: &AssignmentTarget<'_>, out: &mut Vec<(NodeId, Option<String>)>) {
    match t {
        AssignmentTarget::StaticMemberExpression(m) => out.push((m.object.node_id(), Some(m.property.name.to_string()))),
        AssignmentTarget::ComputedMemberExpression(m) => out.push((m.object.node_id(), literal_key(&m.expression))),
        AssignmentTarget::TSNonNullExpression(n) => match n.expression.without_parentheses() {
            Expression::StaticMemberExpression(m) => out.push((m.object.node_id(), Some(m.property.name.to_string()))),
            Expression::ComputedMemberExpression(m) => out.push((m.object.node_id(), literal_key(&m.expression))),
            _ => {}
        },
        AssignmentTarget::ArrayAssignmentTarget(p) => {
            for el in p.elements.iter().flatten() {
                maybe_default_writes(el, out);
            }
            if let Some(rest) = &p.rest {
                target_writes(&rest.target, out);
            }
        }
        AssignmentTarget::ObjectAssignmentTarget(p) => {
            for prop in &p.properties {
                if let AssignmentTargetProperty::AssignmentTargetPropertyProperty(pp) = prop {
                    maybe_default_writes(&pp.binding, out);
                }
            }
            if let Some(rest) = &p.rest {
                target_writes(&rest.target, out);
            }
        }
        _ => {}
    }
}

fn maybe_default_writes(el: &AssignmentTargetMaybeDefault<'_>, out: &mut Vec<(NodeId, Option<String>)>) {
    match el {
        AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(d) => target_writes(&d.binding, out),
        other => {
            if let Some(t) = other.as_assignment_target() {
                target_writes(t, out);
            }
        }
    }
}

/// The property a computed key names where it is written as one, and `None`
/// where only the run knows, which is any property at all.
fn literal_key(e: &Expression<'_>) -> Option<String> {
    match e.without_parentheses() {
        Expression::StringLiteral(s) => Some(s.value.to_string()),
        Expression::NumericLiteral(n) if n.value.fract() == 0.0 && n.value >= 0.0 => Some(format!("{}", n.value as u64)),
        Expression::TemplateLiteral(t) if t.expressions.is_empty() => {
            t.quasis.first().map(|q| q.value.raw.to_string())
        }
        _ => None,
    }
}
