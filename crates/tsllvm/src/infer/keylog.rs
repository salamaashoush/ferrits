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
        let mut marks: Vec<u32> = Vec::new();
        let mut edges = std::mem::take(&mut self.order_edges);
        for f in self.code.clone() {
            self.file = f;
            for node in self.sem().nodes().iter() {
                self.key_log_node(node.kind(), &types, &mut marks, &mut edges);
            }
        }
        for t in std::mem::take(&mut *self.order_reads.borrow_mut()) {
            self.read_layouts(&t, &mut marks, &mut Vec::new());
        }
        let tuples: HashSet<u32> = self.a.tuple_shape.values().copied().collect();
        let eligible = |a: &Analysis, i: u32| !tuples.contains(&i) && a.shapes.get(i as usize).is_some_and(|s| !s.iface);
        for i in marks {
            if eligible(&self.a, i) {
                self.a.shapes[i as usize].ordered = true;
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
            }
            // Twins are one layout in memory, a value of either moved into a
            // slot of the other with no conversion and released as the
            // slot's, so a list on one of them is a list on all of them.
            for group in self.a.layout_twins.clone() {
                if !group.iter().any(|&i| eligible(&self.a, i) && self.a.shapes[i as usize].ordered) {
                    continue;
                }
                for i in group {
                    if eligible(&self.a, i) && !self.a.shapes[i as usize].ordered {
                        self.a.shapes[i as usize].ordered = true;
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
            AstKind::CallExpression(c) => self.key_log_call(c, types, marks, edges, &mut writes),
            AstKind::ObjectExpression(o) => self.key_log_literal(o, types, marks, edges),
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
            }
            _ => {}
        }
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
    ) {
        if !o.properties.iter().any(|p| matches!(p, ObjectPropertyKind::SpreadProperty(_))) {
            return;
        }
        let targets: Vec<u32> =
            types.get(&o.node_id()).into_iter().flatten().flat_map(|t| self.layouts_of(t)).collect();
        if targets.is_empty() {
            return;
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
