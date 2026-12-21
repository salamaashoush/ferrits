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

struct KeyLogWork {
    recorded_by_view: HashMap<u32, Vec<u32>>,
    asserted_by_view: HashMap<u32, Vec<u32>>,
    shapes_by_member: Option<HashMap<String, Vec<u32>>>,
    fitting_cache: HashMap<u32, Vec<u32>>,
    checked_writes: HashSet<(u32, Option<String>)>,
    checked_assign_targets: HashSet<u32>,
    marks: Vec<u32>,
    edges: Vec<(u32, u32)>,
    opens: Vec<u32>,
    obs_order: Vec<bool>,
    obs_open: Vec<bool>,
    obs_deep: Vec<bool>,
    seen_deep_classes: HashSet<String>,
    seen_deep_sums: HashSet<u32>,
    seen_deep_unions: HashSet<u32>,
}

impl KeyLogWork {
    fn new(inf: &Infer<'_>, marks: Vec<u32>, edges: Vec<(u32, u32)>) -> Self {
        let mut recorded_by_view: HashMap<u32, Vec<u32>> = HashMap::default();
        let mut asserted_by_view: HashMap<u32, Vec<u32>> = HashMap::default();
        for &(from, to) in inf.asserted_views.borrow().iter() {
            recorded_by_view.entry(to).or_default().push(from);
            asserted_by_view.entry(to).or_default().push(from);
        }
        for &(from, to) in inf.a.view_sources.read().unwrap().iter() {
            recorded_by_view.entry(to).or_default().push(from);
        }
        let n_shapes = inf.a.shapes.len();
        Self {
            recorded_by_view,
            asserted_by_view,
            shapes_by_member: None,
            fitting_cache: HashMap::default(),
            checked_writes: HashSet::default(),
            checked_assign_targets: HashSet::default(),
            marks,
            edges,
            opens: Vec::new(),
            obs_order: vec![false; n_shapes],
            obs_open: vec![false; n_shapes],
            obs_deep: vec![false; n_shapes],
            seen_deep_classes: HashSet::default(),
            seen_deep_sums: HashSet::default(),
            seen_deep_unions: HashSet::default(),
        }
    }

    fn mark_order(&mut self, s: u32) {
        if let Some(slot) = self.obs_order.get_mut(s as usize) {
            *slot = true;
        }
    }

    fn mark_open(&mut self, s: u32) {
        if let Some(slot) = self.obs_open.get_mut(s as usize) {
            *slot = true;
        }
        self.mark_order(s);
    }

    fn fitting(&mut self, a: &Analysis, view: u32) -> &[u32] {
        if !self.fitting_cache.contains_key(&view) {
            let shape = &a.shapes[view as usize];
            let result = if shape.fields.is_empty() {
                Vec::new()
            } else {
                let by_member = self.shapes_by_member.get_or_insert_with(|| {
                    let mut map: HashMap<String, Vec<u32>> = HashMap::default();
                    for (idx, sh) in a.shapes.iter().enumerate() {
                        let id = idx as u32;
                        for f in &sh.fields {
                            let list = map.entry(f.name.clone()).or_default();
                            if list.last() != Some(&id) {
                                list.push(id);
                            }
                            if let Some((_, prop)) = accessor_half(&f.name) {
                                let plist = map.entry(prop.to_string()).or_default();
                                if plist.last() != Some(&id) {
                                    plist.push(id);
                                }
                            }
                        }
                    }
                    map
                });
                let mut lists: Vec<&[u32]> = Vec::with_capacity(shape.fields.len());
                let mut missing = false;
                for f in &shape.fields {
                    if let Some(list) = by_member.get(&f.name) {
                        lists.push(list.as_slice());
                    } else {
                        missing = true;
                        break;
                    }
                }
                if missing {
                    Vec::new()
                } else {
                    lists.sort_unstable_by_key(|l| l.len());
                    let mut candidates: Vec<u32> =
                        lists[0].iter().copied().filter(|&x| x != view).collect();
                    for &other in &lists[1..] {
                        if candidates.is_empty() {
                            break;
                        }
                        if candidates.len().saturating_mul(8) < other.len() {
                            candidates.retain(|x| other.binary_search(x).is_ok());
                        } else {
                            let mut next = Vec::with_capacity(candidates.len().min(other.len()));
                            let (mut i, mut j) = (0usize, 0usize);
                            while i < candidates.len() && j < other.len() {
                                match candidates[i].cmp(&other[j]) {
                                    std::cmp::Ordering::Less => i += 1,
                                    std::cmp::Ordering::Greater => j += 1,
                                    std::cmp::Ordering::Equal => {
                                        next.push(candidates[i]);
                                        i += 1;
                                        j += 1;
                                    }
                                }
                            }
                            candidates = next;
                        }
                    }
                    candidates.retain(|&x| {
                        let layout = &a.shapes[x as usize];
                        shape.fields.iter().all(|f| {
                            layout.field(&f.name).is_some() || layout.accessed(&f.name).is_some()
                        })
                    });
                    candidates
                }
            };
            self.fitting_cache.insert(view, result);
        }
        &self.fitting_cache[&view]
    }
}

struct KeyLogCtx {
    types: HashMap<NodeId, Vec<Ty>>,
    var_types: HashMap<SymbolId, Vec<Ty>>,
    call_params: HashMap<NodeId, Vec<(Vec<Ty>, bool)>>,
    fn_rets: HashMap<NodeId, Vec<Ty>>,
    class_by_node: HashMap<NodeId, Vec<String>>,
}

enum SpreadEntry {
    Shape(u32),
    Static(Vec<String>),
}

struct SpreadRefreshItem {
    node: NodeId,
    targets: Vec<u32>,
    entries: Vec<SpreadEntry>,
    entry_names: Vec<Vec<String>>,
}

impl<'a> Infer<'a> {
    pub(super) fn settle_key_logs(&mut self) {
        let mut types: HashMap<NodeId, Vec<Ty>> = HashMap::default();
        for (node, t) in &self.a.ty {
            types.entry(*node).or_default().push(t.clone());
        }
        for ((_, node), t) in &self.a.scoped_ty {
            types.entry(*node).or_default().push(t.clone());
        }
        // Recompute spread and rest order mappings now that every body has been
        // typed and every layout's `key_orders` is complete, iterating to a
        // fixed point so chained or self-typed spreads see all orders.
        self.refresh_spread_orders(&types);

        let mut var_types: HashMap<SymbolId, Vec<Ty>> = HashMap::default();
        for (sym, t) in &self.a.var_ty {
            var_types.entry(*sym).or_default().push(t.clone());
        }
        for ((_, sym), t) in &self.a.scoped_var_ty {
            var_types.entry(*sym).or_default().push(t.clone());
        }
        let mut call_params: HashMap<NodeId, Vec<(Vec<Ty>, bool)>> = HashMap::default();
        for ((_, node), key) in &self.a.call_target {
            if let Some(sig) = self.a.fns.get(key) {
                call_params.entry(*node).or_default().push((sig.params.clone(), sig.rest));
            }
        }
        for ((_, node), key) in &self.a.ext_targets {
            if let Some(sig) = self.a.fns.get(key) {
                call_params.entry(*node).or_default().push((sig.params.clone(), sig.rest));
            }
        }
        for ((_, node), lc) in &self.a.local_calls {
            call_params.entry(*node).or_default().push((lc.sig.params.clone(), lc.sig.rest));
        }
        let mut fn_rets: HashMap<NodeId, Vec<Ty>> = HashMap::default();
        for ((_, node), lam) in &self.a.lambdas {
            fn_rets.entry(*node).or_default().push(lam.ret.clone());
        }
        for inst in &self.a.instances {
            if let Some(sig) = self.a.fns.get(&inst.key) {
                fn_rets.entry(inst.node).or_default().push(sig.ret.clone());
            }
        }
        for ext in &self.a.ext_bodies {
            if let Some(sig) = self.a.fns.get(&ext.key) {
                fn_rets.entry(ext.body_node).or_default().push(sig.ret.clone());
            }
        }
        for mi in &self.a.method_instances {
            if let Some(sig) = self.a.classes.get(&mi.class).and_then(|c| c.methods.get(&mi.member)) {
                fn_rets.entry(mi.node).or_default().push(sig.ret.clone());
            }
        }
        let mut class_by_node: HashMap<NodeId, Vec<String>> = HashMap::default();
        for ci in &self.a.class_instances {
            class_by_node.entry(ci.node).or_default().push(ci.key.clone());
        }
        for ((_, node), key) in &self.a.local_class_nodes {
            class_by_node.entry(*node).or_default().push(key.clone());
        }
        let ctx = KeyLogCtx { types, var_types, call_params, fn_rets, class_by_node };

        let mut marks: Vec<u32> = std::mem::take(&mut self.removable);
        // The record a `String` object's properties live in is made empty
        // and written one property at a time, which is the order node keeps.
        marks.extend(self.a.string_props);
        let edges = std::mem::take(&mut self.order_edges);
        let mut work = KeyLogWork::new(self, marks, edges);
        for f in self.code.clone() {
            self.file = f;
            for (local_id, node) in self.sem().nodes().iter_enumerated() {
                self.key_log_node(local_id, node.kind(), &ctx, &mut work);
            }
        }
        // Seed observation sets for layouts already open/ordered, viewed,
        // asserted as views, or boxed into `unknown` (`self.a.described`).
        for (i, sh) in self.a.shapes.iter().enumerate() {
            if sh.open {
                work.mark_open(i as u32);
            } else if sh.ordered {
                work.mark_order(i as u32);
            }
        }
        for i in work.opens.clone() {
            work.mark_open(i);
        }
        let viewed_shapes: Vec<u32> = self.viewed.borrow().iter().copied().collect();
        for s in viewed_shapes {
            self.mark_deep_ty(&Ty::Shape(s), &mut work);
        }
        let asserted_pairs: Vec<(u32, u32)> = self.asserted_views.borrow().clone();
        for &(from, to) in &asserted_pairs {
            self.mark_deep_ty(&Ty::Shape(from), &mut work);
            self.mark_deep_ty(&Ty::Shape(to), &mut work);
        }
        let view_source_pairs: Vec<(u32, u32)> = self.a.view_sources.read().unwrap().iter().copied().collect();
        for &(from, to) in &view_source_pairs {
            self.mark_deep_ty(&Ty::Shape(from), &mut work);
            self.mark_deep_ty(&Ty::Shape(to), &mut work);
        }
        let described_snapshot: Vec<Ty> = self.a.described.clone();
        for d in &described_snapshot {
            if let Ty::Fn(sig) = d.inner() {
                // `sig.ret` is boxed into `unknown` when returning through an
                // erased wrapper; `sig.params` are unboxed *from* `unknown`
                // and remain gated by `obs_open` / `obs_order` below.
                self.mark_deep_ty(&sig.ret, &mut work);
                if let Some(props) = sig.properties {
                    self.mark_deep_ty(&Ty::Shape(props), &mut work);
                }
            } else {
                self.mark_deep_ty(d, &mut work);
            }
        }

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

        // Propagate deep/open/order observations backward across copy edges,
        // across twin groups, from narrower supertypes to wider layouts, and
        // into fields of newly deep-observed shapes.
        let n_shapes = self.a.shapes.len();
        let mut deep_expanded = vec![false; n_shapes];
        loop {
            let mut changed = false;
            for (i, expanded) in deep_expanded.iter_mut().enumerate().take(n_shapes) {
                if work.obs_deep[i] && !*expanded {
                    *expanded = true;
                    if !work.obs_open[i] {
                        work.obs_open[i] = true;
                        changed = true;
                    }
                    if !work.obs_order[i] {
                        work.obs_order[i] = true;
                        changed = true;
                    }
                    let field_tys: Vec<Ty> =
                        self.a.shapes[i].fields.iter().map(|f| f.ty.clone()).collect();
                    let idx_ty = self.a.shapes[i].index_value.clone();
                    for ft in &field_tys {
                        if self.mark_deep_ty(ft, &mut work) {
                            changed = true;
                        }
                    }
                    if let Some(iv) = &idx_ty
                        && self.mark_deep_ty(iv, &mut work)
                    {
                        changed = true;
                    }
                }
            }
            if propagate_observations(
                &work.edges,
                &unique_twins,
                &widened_entries,
                &mut work.obs_deep,
                &mut work.obs_open,
                &mut work.obs_order,
            ) {
                changed = true;
            }
            if !changed {
                break;
            }
        }

        let KeyLogWork { mut marks, edges, mut opens, obs_order, obs_open, .. } = work;
        let mut read_candidates: Vec<u32> = Vec::new();
        let mut read_seen: HashSet<u32> = HashSet::default();
        for t in std::mem::take(&mut *self.order_reads.borrow_mut()) {
            self.read_layouts(&t, &mut read_candidates, &mut read_seen);
        }
        // Any function boxed into `unknown` (`self.a.described`) may be called
        // through `ts.fn.to_erased`, which reads each parameter out of `unknown`:
        // include its parameter layouts in `read_candidates` so those whose
        // excess properties or key order can be observed stay `open`/`ordered`,
        // while pure declared-field-only parameter shapes avoid rest/key-log overhead.
        for d in &self.a.described {
            if let Ty::Fn(sig) = d.inner() {
                for p in &sig.params {
                    self.read_layouts(p, &mut read_candidates, &mut read_seen);
                }
            }
        }
        gate_read_candidates(&read_candidates, &obs_open, &obs_order, &mut opens, &mut marks);
        // And a layout asserted to another, whose members past its own are
        // read out of what it keeps.
        opens.extend(asserted_pairs.iter().map(|(asserted, _)| *asserted));
        self.a.asserted_views = asserted_pairs;
        self.a.asserted_views.sort_unstable();
        self.a.asserted_views.dedup();
        marks.extend(opens.iter().copied());
        // A write through a slot of one layout lands on whichever wider
        // layout the prefix rule let into it, so that one keeps a list too.
        for i in marks.clone() {
            marks.extend(self.a.widened.get(&i).iter().flat_map(|v| v.iter()).copied());
        }
        let tuples: HashSet<u32> = self.a.tuple_shape.values().copied().collect();
        let eligible_v: Vec<bool> = (0..n_shapes)
            .map(|i| !tuples.contains(&(i as u32)) && !self.a.shapes[i].iface)
            .collect();
        // A layout the runtime builds is allocated in C at the size of its
        // fields, so neither it nor a layout that is the same bytes under
        // another index has anywhere to keep a record.
        let runtime_v: Vec<bool> = self
            .a
            .shapes
            .iter()
            .map(|s| s.null_proto || s.name.as_deref().is_some_and(|n| n.starts_with("@rec ")))
            .collect();
        let fixed_v: Vec<bool> = (0..n_shapes)
            .map(|i| {
                runtime_v[i]
                    || self.a.layout_twins.get(i).is_some_and(|twins| {
                        twins
                            .iter()
                            .any(|&t| runtime_v.get(t as usize).copied().unwrap_or(false))
                    })
            })
            .collect();
        let eligible = |i: u32| eligible_v.get(i as usize).copied().unwrap_or(false);
        let opens_to = |i: u32| eligible(i) && !fixed_v.get(i as usize).copied().unwrap_or(false);
        for i in marks {
            if eligible(i) {
                self.a.shapes[i as usize].ordered = true;
            }
        }
        for i in opens {
            if opens_to(i) {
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
                if !eligible(source) || !eligible(copy) {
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
                if self.a.shapes[source as usize].open && !self.a.shapes[copy as usize].open && opens_to(copy) {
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
            for (narrow, wides) in &widened_entries {
                let narrow = *narrow;
                if self.a.shapes[narrow as usize].open || !opens_to(narrow) {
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
            for group in &unique_twins {
                if !group.iter().any(|&i| eligible(i) && self.a.shapes[i as usize].ordered) {
                    continue;
                }
                let open = group.iter().any(|&i| self.a.shapes[i as usize].open);
                for &i in group.iter() {
                    if eligible(i) && !self.a.shapes[i as usize].ordered {
                        self.a.shapes[i as usize].ordered = true;
                        changed = true;
                    }
                    if open && opens_to(i) && !self.a.shapes[i as usize].open {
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

    fn resolved_key_name(&self, key: &PropertyKey<'_>) -> Option<String> {
        if let Some(n) = field_name(key) {
            return Some(n);
        }
        let expr = key.as_expression()?;
        self.a
            .key_names
            .get(&expr.node_id())
            .cloned()
            .or_else(|| {
                self.a
                    .scoped_key_names
                    .iter()
                    .find(|((_, n), _)| *n == expr.node_id())
                    .map(|(_, v)| v.clone())
            })
    }

    fn refresh_spread_orders(&mut self, types: &HashMap<NodeId, Vec<Ty>>) {
        let mut spread_items: Vec<SpreadRefreshItem> = Vec::new();
        for f in self.code.clone() {
            self.file = f;
            for node in self.sem().nodes().iter() {
                let AstKind::ObjectExpression(o) = node.kind() else { continue };
                if !o.properties.iter().any(|p| matches!(p, ObjectPropertyKind::SpreadProperty(_))) {
                    continue;
                }
                if self.a.spread_members.contains_key(&o.node_id()) {
                    continue;
                }
                let mut targets: Vec<u32> = Vec::new();
                for t in types.get(&o.node_id()).into_iter().flatten() {
                    if let Ty::Shape(i) = t.inner()
                        && !targets.contains(i)
                    {
                        targets.push(*i);
                    }
                }
                if let Some(&acc) = self.a.accessor_layouts.get(&o.node_id())
                    && !targets.contains(&acc)
                {
                    targets.push(acc);
                }
                if targets.is_empty() {
                    continue;
                }
                let mut entries: Vec<SpreadEntry> = Vec::with_capacity(o.properties.len());
                let mut entry_names: Vec<Vec<String>> = Vec::with_capacity(o.properties.len());
                for prop in &o.properties {
                    match prop {
                        ObjectPropertyKind::SpreadProperty(sp) => {
                            let arg_id = sp.argument.node_id();
                            let is_special = self.a.dynamic_spreads.contains(&arg_id)
                                || self.a.conditional_spreads.contains(&arg_id)
                                || (!self.a.ty.contains_key(&arg_id)
                                    && (self.a.scoped_dynamic_spreads.iter().any(|(_, n)| *n == arg_id)
                                        || self
                                            .a
                                            .scoped_conditional_spreads
                                            .iter()
                                            .any(|(_, n)| *n == arg_id)));
                            let arg_ty = self.a.ty.get(&arg_id).or_else(|| {
                                let list = types.get(&arg_id)?;
                                list.iter()
                                    .find(|t| {
                                        matches!(
                                            t.inner(),
                                            Ty::Shape(si)
                                                if self
                                                    .a
                                                    .shapes
                                                    .get(*si as usize)
                                                    .is_some_and(|sh| sh.key_orders.len() > 1)
                                        )
                                    })
                                    .or_else(|| list.first())
                            });
                            let names: Vec<String> = arg_ty
                                .and_then(|t| self.a.enumerable_fields(t.inner()))
                                .map(|fs| fs.into_iter().map(|f| f.name).collect())
                                .unwrap_or_default();
                            let entry = if !is_special
                                && let Some(Ty::Shape(si)) = arg_ty.map(Ty::inner)
                            {
                                SpreadEntry::Shape(*si)
                            } else {
                                SpreadEntry::Static(names.clone())
                            };
                            entries.push(entry);
                            entry_names.push(names);
                        }
                        ObjectPropertyKind::ObjectProperty(p) => {
                            let names: Vec<String> = self.resolved_key_name(&p.key).into_iter().collect();
                            entries.push(SpreadEntry::Static(names.clone()));
                            entry_names.push(names);
                        }
                    }
                }
                if entries.iter().any(|e| matches!(e, SpreadEntry::Shape(_))) {
                    spread_items.push(SpreadRefreshItem {
                        node: o.node_id(),
                        targets,
                        entries,
                        entry_names,
                    });
                }
            }
        }
        if spread_items.is_empty() && self.order_edges.is_empty() {
            return;
        }
        settle_spread_and_rest_orders(
            &mut self.a.shapes,
            &mut self.a.spread_orders,
            &spread_items,
            &self.order_edges,
        );
    }

    fn key_log_node(
        &self,
        local_id: oxc_syntax::node::NodeId,
        kind: AstKind<'a>,
        ctx: &KeyLogCtx,
        work: &mut KeyLogWork,
    ) {
        let types = &ctx.types;
        let mut writes: Vec<(NodeId, Option<String>)> = Vec::new();
        match kind {
            AstKind::AssignmentExpression(a) => {
                target_writes(&a.left, &mut writes);
                if matches!(&a.left, AssignmentTarget::ObjectAssignmentTarget(p) if p.rest.is_some())
                {
                    self.mark_node_open(a.right.node_id(), types, work);
                }
                self.observe_assign_dict_flow(a, ctx, work);
            }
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
                self.mark_node_open(s.right.node_id(), types, work);
            }
            AstKind::ForOfStatement(s) => {
                if let Some(t) = s.left.as_assignment_target() {
                    target_writes(t, &mut writes);
                }
            }
            AstKind::BinaryExpression(b) if b.operator == BinaryOperator::In => {
                let key = literal_key(&b.left);
                for t in types.get(&b.right.node_id()).into_iter().flatten() {
                    for s in self.layouts_of(t) {
                        let undeclared = key.as_deref().is_none_or(|k| {
                            let sh = &self.a.shapes[s as usize];
                            sh.field(k).is_none() && sh.accessed(k).is_none()
                        });
                        if undeclared {
                            work.mark_open(s);
                        }
                    }
                }
            }
            AstKind::ComputedMemberExpression(m) => {
                let key = literal_key(&m.expression);
                for t in types.get(&m.object.node_id()).into_iter().flatten() {
                    for s in self.layouts_of(t) {
                        let undeclared = key.as_deref().is_none_or(|k| {
                            let sh = &self.a.shapes[s as usize];
                            sh.field(k).is_none() && sh.accessed(k).is_none()
                        });
                        if undeclared {
                            work.mark_open(s);
                        }
                    }
                }
            }
            AstKind::StaticMemberExpression(m) => {
                let name = m.property.name.as_str();
                for t in types.get(&m.object.node_id()).into_iter().flatten() {
                    for s in self.layouts_of(t) {
                        let sh = &self.a.shapes[s as usize];
                        if matches!(name, "hasOwnProperty" | "propertyIsEnumerable")
                            || (!matches!(
                                name,
                                "toString" | "valueOf" | "toLocaleString" | "constructor" | "__proto__"
                            ) && sh.field(name).is_none()
                                && sh.accessed(name).is_none())
                        {
                            work.mark_open(s);
                        }
                    }
                }
            }
            AstKind::ObjectPattern(p) if p.rest.is_some() => {
                self.mark_node_open(p.node_id(), types, work);
            }
            AstKind::VariableDeclarator(d) => {
                if let Some(init) = &d.init {
                    if matches!(&d.id, BindingPattern::ObjectPattern(p) if p.rest.is_some()) {
                        self.mark_node_open(init.node_id(), types, work);
                    }
                    for src in types.get(&init.node_id()).into_iter().flatten() {
                        self.observe_binding_dict_flow(&d.id, src, ctx, work);
                    }
                }
            }
            AstKind::AssignmentPattern(ap) => {
                for src in types.get(&ap.right.node_id()).into_iter().flatten() {
                    self.observe_binding_dict_flow(&ap.left, src, ctx, work);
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
            AstKind::CallExpression(c) => {
                self.key_log_call(c, types, work, &mut writes);
                self.observe_call(c, types, work);
                self.observe_call_dict_flow(c, ctx, work);
            }
            AstKind::NewExpression(n) => {
                self.observe_new(n, types, work);
                self.observe_new_dict_flow(n, ctx, work);
            }
            AstKind::ObjectExpression(o) => {
                self.key_log_literal(o, types, work);
                self.observe_object_dict_flow(o, types, work);
            }
            AstKind::ArrayExpression(arr) => {
                self.observe_array_dict_flow(arr, types, work);
            }
            AstKind::ReturnStatement(r) => {
                if let Some(arg) = &r.argument {
                    self.observe_return_dict_flow(local_id, arg.node_id(), ctx, work);
                }
            }
            AstKind::ArrowFunctionExpression(af) => {
                if let Some(expr) = af.body.as_expression() {
                    let mut rets: Vec<Ty> = ctx.fn_rets.get(&af.node_id()).cloned().unwrap_or_default();
                    for t in types.get(&af.node_id()).into_iter().flatten() {
                        if let Ty::Fn(sig) = t.inner() {
                            let ret = if af.r#async {
                                match sig.ret.inner() {
                                    Ty::Promise(inner) => (**inner).clone(),
                                    _ => sig.ret.clone(),
                                }
                            } else {
                                sig.ret.clone()
                            };
                            rets.push(ret);
                        }
                    }
                    for src in types.get(&expr.node_id()).into_iter().flatten() {
                        for dst in &rets {
                            self.observe_dict_flow(src, dst, work);
                        }
                    }
                }
            }
            AstKind::TSAsExpression(a) => {
                for src in types.get(&a.expression.node_id()).into_iter().flatten() {
                    for dst in types.get(&a.node_id()).into_iter().flatten() {
                        self.observe_dict_flow(src, dst, work);
                    }
                }
            }
            AstKind::TSTypeAssertion(a) => {
                for src in types.get(&a.expression.node_id()).into_iter().flatten() {
                    for dst in types.get(&a.node_id()).into_iter().flatten() {
                        self.observe_dict_flow(src, dst, work);
                    }
                }
            }
            AstKind::ConditionalExpression(c) => {
                for dst in types.get(&c.node_id()).into_iter().flatten() {
                    for src in types.get(&c.consequent.node_id()).into_iter().flatten() {
                        self.observe_dict_flow(src, dst, work);
                    }
                    for src in types.get(&c.alternate.node_id()).into_iter().flatten() {
                        self.observe_dict_flow(src, dst, work);
                    }
                }
            }
            AstKind::LogicalExpression(l) => {
                for dst in types.get(&l.node_id()).into_iter().flatten() {
                    for src in types.get(&l.left.node_id()).into_iter().flatten() {
                        self.observe_dict_flow(src, dst, work);
                    }
                    for src in types.get(&l.right.node_id()).into_iter().flatten() {
                        self.observe_dict_flow(src, dst, work);
                    }
                }
            }
            AstKind::PropertyDefinition(p) => {
                if let Some(val) = &p.value
                    && let Some(name) = self.resolved_key_name(&p.key)
                {
                    self.observe_class_prop_dict_flow(local_id, &name, p.r#static, val.node_id(), ctx, work);
                }
            }
            _ => {}
        }
        for (object, name) in writes {
            for t in types.get(&object).into_iter().flatten() {
                for s in self.layouts_of(t) {
                    if !work.checked_writes.insert((s, name.clone())) {
                        continue;
                    }
                    let fields = &self.a.shapes[s as usize].fields;
                    let optional = match &name {
                        Some(name) => fields.iter().any(|f| &f.name == name && f.may_be_absent()),
                        None => fields.iter().any(Field::may_be_absent),
                    };
                    if optional {
                        work.marks.push(s);
                    }
                    // A write through a view lands on whichever value is
                    // behind it, and one made at a layout without the member
                    // keeps it with what it has past its type.
                    let named: Vec<&str> = match &name {
                        Some(name) => vec![name.as_str()],
                        None => fields.iter().map(|f| f.name.as_str()).collect(),
                    };
                    if let Some(recorded) = work.recorded_by_view.get(&s) {
                        for &from in recorded {
                            let layout = &self.a.shapes[from as usize];
                            if named.iter().any(|n| layout.field(n).is_none() && layout.accessed(n).is_none()) {
                                work.opens.push(from);
                            }
                        }
                    }
                    // Every layout in `fitting(s)` already has all fields of
                    // `s`, so it can only miss `name` when `name` is an
                    // undeclared property on `s`.
                    if let Some(n) = name.as_deref()
                        && self.a.shapes[s as usize].field(n).is_none()
                    {
                        let fitting = work.fitting(&self.a, s).to_vec();
                        for from in fitting {
                            let layout = &self.a.shapes[from as usize];
                            if layout.field(n).is_none() && layout.accessed(n).is_none() {
                                work.opens.push(from);
                            }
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
        work: &mut KeyLogWork,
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
                if results.is_empty() {
                    for arg in &c.arguments {
                        self.mark_arg_open(arg, types, work);
                    }
                }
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
                    work.opens.extend(results.iter().copied());
                }
                let mut earlier: Vec<u32> = Vec::new();
                for (at, arg) in args.iter().enumerate() {
                    let sources: Vec<u32> =
                        types.get(&arg.node_id()).into_iter().flatten().flat_map(|t| self.layouts_of(t)).collect();
                    for &s in &sources {
                        for &r in &results {
                            if r != s {
                                work.edges.push((s, r));
                                let r_has_extra = self.a.shapes[r as usize].fields.iter().any(|f| {
                                    let sh = &self.a.shapes[s as usize];
                                    sh.field(&f.name).is_none() && sh.accessed(&f.name).is_none()
                                });
                                if r_has_extra {
                                    work.mark_open(s);
                                }
                            }
                        }
                        // A new object made from a value of a layout made in
                        // more than one order has the source's, which only
                        // the source knows.
                        if self.a.shapes[s as usize].key_orders.len() > 1 && !results.contains(&s) {
                            work.marks.extend(results.iter().copied());
                        }
                        if at == 0 {
                            continue;
                        }
                        for f in &self.a.shapes[s as usize].fields {
                            let optional_in = |i: u32| {
                                self.a.shapes[i as usize].fields.iter().any(|g| g.name == f.name && g.may_be_absent())
                            };
                            if results.iter().any(|&r| optional_in(r)) || earlier.iter().any(|&e| optional_in(e)) {
                                work.marks.extend(results.iter().copied());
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
                            if work.checked_assign_targets.insert(t) {
                                work.opens.push(t);
                                if let Some(recorded) = work.recorded_by_view.get(&t) {
                                    work.opens.extend(recorded.iter().copied());
                                }
                                let fitting = work.fitting(&self.a, t).to_vec();
                                work.opens.extend(fitting);
                            }
                        }
                    }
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
        work: &mut KeyLogWork,
    ) {
        if !o.properties.iter().any(|p| matches!(p, ObjectPropertyKind::SpreadProperty(_))) {
            return;
        }
        let targets: Vec<u32> =
            types.get(&o.node_id()).into_iter().flatten().flat_map(|t| self.layouts_of(t)).collect();
        if targets.is_empty() {
            for p in &o.properties {
                if let ObjectPropertyKind::SpreadProperty(sp) = p {
                    self.mark_node_open(sp.argument.node_id(), types, work);
                }
            }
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
            work.opens.extend(targets.iter().copied());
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
                        if let Ty::Shape(view) | Ty::Iface(view) = t.inner()
                            && let Some(asserted) = work.asserted_by_view.get(view)
                        {
                            layouts.extend(asserted.iter().copied());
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
                        work.edges.push((s, t));
                        let t_has_extra = self.a.shapes[t as usize].fields.iter().any(|f| {
                            let sh = &self.a.shapes[s as usize];
                            sh.field(&f.name).is_none() && sh.accessed(&f.name).is_none()
                        });
                        if t_has_extra {
                            work.mark_open(s);
                        }
                    }
                }
                let fields = &self.a.shapes[s as usize].fields;
                let moves = entries[at + 1..].iter().flat_map(|(_, names)| names).any(|n| {
                    fields.iter().any(|f| &f.name == n && f.may_be_absent())
                });
                if moves {
                    work.marks.extend(targets.iter().copied());
                }
            }
        }
    }

    fn observe_call(
        &self,
        c: &CallExpression<'a>,
        types: &HashMap<NodeId, Vec<Ty>>,
        work: &mut KeyLogWork,
    ) {
        match c.callee.without_parentheses() {
            Expression::StaticMemberExpression(callee) => {
                let prop = callee.property.name.as_str();
                if let Expression::Identifier(owner) = callee.object.without_parentheses() {
                    match (owner.name.as_str(), prop) {
                        (
                            "Object",
                            "keys"
                            | "values"
                            | "entries"
                            | "getOwnPropertyNames"
                            | "getOwnPropertyDescriptors"
                            | "getOwnPropertySymbols"
                            | "hasOwn"
                            | "getOwnPropertyDescriptor"
                            | "defineProperty"
                            | "defineProperties"
                            | "create"
                            | "setPrototypeOf",
                        )
                        | (
                            "Reflect",
                            "ownKeys"
                            | "get"
                            | "has"
                            | "getOwnPropertyDescriptor"
                            | "set"
                            | "deleteProperty"
                            | "defineProperty"
                            | "setPrototypeOf",
                        ) => {
                            for arg in &c.arguments {
                                self.mark_arg_open(arg, types, work);
                            }
                            return;
                        }
                        ("JSON", "stringify")
                        | ("console", _)
                        | ("assert", _)
                        | ("subtle", _)
                        | (
                            "util",
                            "inspect" | "format" | "formatWithOptions" | "isDeepStrictEqual",
                        ) => {
                            for arg in &c.arguments {
                                self.mark_arg_deep(arg, types, work);
                            }
                            return;
                        }
                        _ => {}
                    }
                }
                match prop {
                    "deepStrictEqual"
                    | "deepEqual"
                    | "notDeepStrictEqual"
                    | "notDeepEqual"
                    | "partialDeepStrictEqual"
                    | "isDeepStrictEqual"
                    | "inspect"
                    | "format"
                    | "formatWithOptions"
                    | "stringify"
                    | "toEqual"
                    | "toStrictEqual"
                    | "toMatchObject"
                    | "postMessage"
                    | "importKey"
                    | "exportKey"
                    | "generateKey"
                    | "encrypt"
                    | "decrypt"
                    | "sign"
                    | "verify"
                    | "deriveKey"
                    | "deriveBits"
                    | "wrapKey"
                    | "unwrapKey" => {
                        for t in types.get(&callee.object.node_id()).into_iter().flatten() {
                            self.mark_deep_ty(t, work);
                        }
                        for arg in &c.arguments {
                            self.mark_arg_deep(arg, types, work);
                        }
                    }
                    "hasOwnProperty" | "propertyIsEnumerable" => {
                        self.mark_node_open(callee.object.node_id(), types, work);
                    }
                    "call" | "apply" | "bind" => {
                        if let Expression::StaticMemberExpression(inner) =
                            callee.object.without_parentheses()
                            && matches!(
                                inner.property.name.as_str(),
                                "hasOwnProperty"
                                    | "propertyIsEnumerable"
                                    | "keys"
                                    | "values"
                                    | "entries"
                                    | "getOwnPropertyNames"
                                    | "getOwnPropertyDescriptors"
                                    | "getOwnPropertySymbols"
                                    | "ownKeys"
                            )
                        {
                            for arg in &c.arguments {
                                self.mark_arg_open(arg, types, work);
                            }
                        }
                    }
                    _ => {}
                }
            }
            Expression::Identifier(id) => {
                if matches!(
                    id.name.as_str(),
                    "structuredClone"
                        | "inspect"
                        | "format"
                        | "formatWithOptions"
                        | "deepStrictEqual"
                        | "deepEqual"
                        | "notDeepStrictEqual"
                        | "notDeepEqual"
                        | "partialDeepStrictEqual"
                        | "isDeepStrictEqual"
                        | "expect"
                ) {
                    for arg in &c.arguments {
                        self.mark_arg_deep(arg, types, work);
                    }
                }
            }
            _ => {}
        }
    }

    fn observe_new(
        &self,
        n: &NewExpression<'a>,
        types: &HashMap<NodeId, Vec<Ty>>,
        work: &mut KeyLogWork,
    ) {
        let ctor_name = match n.callee.without_parentheses() {
            Expression::Identifier(id) => Some(id.name.as_str()),
            Expression::StaticMemberExpression(m) => Some(m.property.name.as_str()),
            _ => None,
        };
        if matches!(
            ctor_name,
            Some("Worker" | "MessageChannel" | "URLSearchParams" | "Headers" | "Request" | "Response")
        ) {
            for arg in &n.arguments {
                self.mark_arg_deep(arg, types, work);
            }
        }
    }

    fn observe_dict_flow(&self, src: &Ty, dst: &Ty, work: &mut KeyLogWork) {
        observe_dict_flow_in(&self.a, src, dst, &mut work.obs_open, &mut work.obs_order, 0);
    }

    fn observe_binding_dict_flow(
        &self,
        pat: &BindingPattern<'a>,
        src: &Ty,
        ctx: &KeyLogCtx,
        work: &mut KeyLogWork,
    ) {
        match pat {
            BindingPattern::BindingIdentifier(id) => {
                if let Some(sym) = self.binding_sym(id) {
                    for dst in ctx.var_types.get(&sym).into_iter().flatten() {
                        self.observe_dict_flow(src, dst, work);
                    }
                }
            }
            BindingPattern::AssignmentPattern(ap) => {
                self.observe_binding_dict_flow(&ap.left, src, ctx, work);
            }
            BindingPattern::ObjectPattern(op) => {
                for prop in &op.properties {
                    let Some(name) = self.resolved_key_name(&prop.key) else { continue };
                    for ft in self.member_tys_of(src, &name) {
                        self.observe_binding_dict_flow(&prop.value, &ft, ctx, work);
                    }
                }
            }
            BindingPattern::ArrayPattern(ap) => {
                for (i, el) in ap.elements.iter().enumerate() {
                    let Some(el) = el else { continue };
                    for et in self.elem_tys_of(src, i) {
                        self.observe_binding_dict_flow(el, &et, ctx, work);
                    }
                }
            }
        }
    }

    fn member_tys_of(&self, obj: &Ty, name: &str) -> Vec<Ty> {
        let mut out = Vec::new();
        match obj.inner() {
            Ty::Shape(s) | Ty::Iface(s) => {
                if let Some(sh) = self.a.shapes.get(*s as usize) {
                    if let Some((_, f)) = sh.field(name) {
                        out.push(f.ty.clone());
                    } else if let Some(iv) = &sh.index_value {
                        out.push(iv.clone());
                    }
                }
            }
            Ty::Class(cls) => {
                let mut cur = Some(cls.as_str());
                while let Some(c) = cur {
                    let Some(ci) = self.a.classes.get(c) else { break };
                    if let Some(f) = ci.fields.iter().find(|f| f.name == name) {
                        out.push(f.ty.clone());
                        break;
                    }
                    if let Some(sig) = ci.setters.get(name)
                        && let Some(p) = sig.params.first()
                    {
                        out.push(p.clone());
                        break;
                    }
                    if let Some(iv) = &ci.index_value {
                        out.push(iv.clone());
                        break;
                    }
                    cur = ci.base.as_deref();
                }
            }
            Ty::Dict(v) => out.push((**v).clone()),
            Ty::Indexed { object, value } => {
                let mut from_obj = self.member_tys_of(object, name);
                if from_obj.is_empty() {
                    out.push((**value).clone());
                } else {
                    out.append(&mut from_obj);
                }
            }
            Ty::Union(u) => {
                if let Some(un) = self.a.unions.get(*u as usize) {
                    for (_, owner) in &un.members {
                        match owner {
                            crate::mir::FieldOwner::Shape(i) => {
                                out.extend(self.member_tys_of(&Ty::Shape(*i), name));
                            }
                            crate::mir::FieldOwner::Class(c) => {
                                out.extend(self.member_tys_of(&Ty::Class(c.clone()), name));
                            }
                            _ => {}
                        }
                    }
                }
            }
            Ty::Sum(u) => {
                if let Some(sum) = self.a.sums.get(*u as usize) {
                    for m in &sum.members {
                        out.extend(self.member_tys_of(m, name));
                    }
                }
            }
            _ => {}
        }
        out
    }

    fn elem_tys_of(&self, seq: &Ty, index: usize) -> Vec<Ty> {
        match seq.inner() {
            Ty::Array(e) | Ty::ArrayMin(e, _) => vec![(**e).clone()],
            Ty::Tuple(items) => items.get(index).cloned().into_iter().collect(),
            Ty::OpenTuple(ot) => {
                if let Some(h) = ot.head.get(index) {
                    vec![h.clone()]
                } else {
                    vec![ot.rest.clone()]
                }
            }
            _ => Vec::new(),
        }
    }

    fn observe_assign_dict_flow(
        &self,
        a: &AssignmentExpression<'a>,
        ctx: &KeyLogCtx,
        work: &mut KeyLogWork,
    ) {
        let Some(srcs) = ctx.types.get(&a.right.node_id()) else { return };
        let mut dsts: Vec<Ty> = Vec::new();
        match &a.left {
            AssignmentTarget::AssignmentTargetIdentifier(id) => {
                if let Some(sym) = self.sym_of(id) {
                    dsts.extend(ctx.var_types.get(&sym).into_iter().flatten().cloned());
                }
            }
            AssignmentTarget::StaticMemberExpression(m) => {
                dsts.extend(ctx.types.get(&m.node_id()).into_iter().flatten().cloned());
                for ot in ctx.types.get(&m.object.node_id()).into_iter().flatten() {
                    dsts.extend(self.member_tys_of(ot, m.property.name.as_str()));
                }
            }
            AssignmentTarget::ComputedMemberExpression(m) => {
                dsts.extend(ctx.types.get(&m.node_id()).into_iter().flatten().cloned());
                let key = literal_key(&m.expression);
                for ot in ctx.types.get(&m.object.node_id()).into_iter().flatten() {
                    match ot.inner() {
                        Ty::Dict(v) | Ty::Array(v) | Ty::ArrayMin(v, _) => dsts.push((**v).clone()),
                        _ => {
                            if let Some(k) = key.as_deref() {
                                dsts.extend(self.member_tys_of(ot, k));
                            } else if let Ty::Shape(s) | Ty::Iface(s) = ot.inner()
                                && let Some(iv) = self.a.shapes.get(*s as usize).and_then(|sh| sh.index_value.as_ref())
                            {
                                dsts.push(iv.clone());
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        for src in srcs {
            for dst in &dsts {
                self.observe_dict_flow(src, dst, work);
            }
        }
    }

    fn observe_args_against_params(
        &self,
        args: &[Argument<'a>],
        params: &[Ty],
        rest: bool,
        types: &HashMap<NodeId, Vec<Ty>>,
        work: &mut KeyLogWork,
    ) {
        for (i, arg) in args.iter().enumerate() {
            let param_ty = if rest && !params.is_empty() && i >= params.len() - 1 {
                match params.last().map(Ty::inner) {
                    Some(Ty::Array(e) | Ty::ArrayMin(e, _)) => Some((**e).clone()),
                    _ => None,
                }
            } else {
                params.get(i).cloned()
            };
            let Some(dst) = param_ty else { continue };
            match arg {
                Argument::SpreadElement(sp) => {
                    let arr_dst = Ty::Array(Arc::new(dst));
                    for src in types.get(&sp.argument.node_id()).into_iter().flatten() {
                        self.observe_dict_flow(src, &arr_dst, work);
                    }
                }
                _ => {
                    if let Some(expr) = arg.as_expression() {
                        for src in types.get(&expr.node_id()).into_iter().flatten() {
                            self.observe_dict_flow(src, &dst, work);
                        }
                    }
                }
            }
        }
    }

    fn observe_call_dict_flow(
        &self,
        c: &CallExpression<'a>,
        ctx: &KeyLogCtx,
        work: &mut KeyLogWork,
    ) {
        if c.arguments.is_empty() {
            return;
        }
        let types = &ctx.types;
        let mut sigs: Vec<(Vec<Ty>, bool)> = ctx.call_params.get(&c.node_id()).cloned().unwrap_or_default();
        for t in types.get(&c.callee.node_id()).into_iter().flatten() {
            if let Ty::Fn(sig) = t.inner() {
                sigs.push((sig.params.clone(), sig.rest));
            }
        }
        match c.callee.without_parentheses() {
            Expression::Identifier(id) => {
                if let Some(key) = self.a.fn_scope[self.file as usize].get(id.name.as_str())
                    && let Some(sig) = self.a.fns.get(key)
                {
                    sigs.push((sig.params.clone(), sig.rest));
                }
                if let Some(sym) = self.sym_of(id) {
                    for t in ctx.var_types.get(&sym).into_iter().flatten() {
                        if let Ty::Fn(sig) = t.inner() {
                            sigs.push((sig.params.clone(), sig.rest));
                        }
                    }
                }
            }
            Expression::StaticMemberExpression(m) => {
                let prop = m.property.name.as_str();
                if let Expression::Identifier(owner) = m.object.without_parentheses()
                    && owner.name.as_str() == "Promise"
                    && prop == "resolve"
                    && let Some(arg0) = c.arguments.first().and_then(|a| a.as_expression())
                {
                    for rt in types.get(&c.node_id()).into_iter().flatten() {
                        if let Ty::Promise(inner) = rt.inner() {
                            for src in types.get(&arg0.node_id()).into_iter().flatten() {
                                self.observe_dict_flow(src, inner, work);
                            }
                        }
                    }
                }
                for ot in types.get(&m.object.node_id()).into_iter().flatten() {
                    match ot.inner() {
                        Ty::Class(cls) => {
                            let mut cur = Some(cls.as_str());
                            while let Some(cname) = cur {
                                let Some(ci) = self.a.classes.get(cname) else { break };
                                if let Some(sig) = ci.methods.get(prop) {
                                    sigs.push((sig.params.clone(), sig.rest));
                                    break;
                                }
                                cur = ci.base.as_deref();
                            }
                        }
                        Ty::Shape(s) | Ty::Iface(s) => {
                            if let Some((_, f)) = self.a.shapes.get(*s as usize).and_then(|sh| sh.field(prop))
                                && let Ty::Fn(sig) = f.ty.inner()
                            {
                                sigs.push((sig.params.clone(), sig.rest));
                            }
                        }
                        Ty::Array(elem) | Ty::ArrayMin(elem, _) => {
                            if matches!(prop, "push" | "unshift") {
                                sigs.push((vec![Ty::Array(Arc::clone(elem))], true));
                            } else if prop == "fill" {
                                sigs.push((vec![(**elem).clone()], false));
                            }
                        }
                        Ty::Map(k, v) if prop == "set" => {
                            sigs.push((vec![(**k).clone(), (**v).clone()], false));
                        }
                        Ty::Set(elem) if prop == "add" => {
                            sigs.push((vec![(**elem).clone()], false));
                        }
                        Ty::Module(Dep::File(fid)) => {
                            if let Some(key) = self
                                .a
                                .exports
                                .get(*fid as usize)
                                .and_then(|e| e.get(prop))
                                .and_then(|ev| ev.func.as_deref())
                                && let Some(sig) = self.a.fns.get(key)
                            {
                                sigs.push((sig.params.clone(), sig.rest));
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        for (params, rest) in &sigs {
            self.observe_args_against_params(&c.arguments, params, *rest, types, work);
        }
    }

    fn observe_new_dict_flow(
        &self,
        n: &NewExpression<'a>,
        ctx: &KeyLogCtx,
        work: &mut KeyLogWork,
    ) {
        if n.arguments.is_empty() {
            return;
        }
        let types = &ctx.types;
        let mut sigs: Vec<(Vec<Ty>, bool)> = Vec::new();
        for t in types.get(&n.node_id()).into_iter().flatten() {
            if let Ty::Class(cls) = t.inner()
                && let Some(ci) = self.a.classes.get(cls)
                && let Some(params) = &ci.ctor
            {
                sigs.push((params.clone(), ci.ctor_rest));
            }
        }
        for t in types.get(&n.callee.node_id()).into_iter().flatten() {
            if let Ty::Fn(sig) = t.inner() {
                sigs.push((sig.params.clone(), sig.rest));
            }
        }
        for (params, rest) in &sigs {
            self.observe_args_against_params(&n.arguments, params, *rest, types, work);
        }
    }

    fn observe_object_dict_flow(
        &self,
        o: &ObjectExpression<'a>,
        types: &HashMap<NodeId, Vec<Ty>>,
        work: &mut KeyLogWork,
    ) {
        let Some(obj_tys) = types.get(&o.node_id()) else { return };
        for ot in obj_tys {
            match ot.inner() {
                Ty::Dict(v) => {
                    for prop in &o.properties {
                        match prop {
                            ObjectPropertyKind::ObjectProperty(p) => {
                                for src in types.get(&p.value.node_id()).into_iter().flatten() {
                                    self.observe_dict_flow(src, v, work);
                                }
                            }
                            ObjectPropertyKind::SpreadProperty(sp) => {
                                for src in types.get(&sp.argument.node_id()).into_iter().flatten() {
                                    self.observe_dict_flow(src, ot, work);
                                }
                            }
                        }
                    }
                }
                Ty::Shape(s) | Ty::Iface(s) => {
                    let Some(sh) = self.a.shapes.get(*s as usize) else { continue };
                    for prop in &o.properties {
                        if let ObjectPropertyKind::ObjectProperty(p) = prop {
                            let dst = self
                                .resolved_key_name(&p.key)
                                .and_then(|name| sh.field(&name).map(|(_, f)| &f.ty))
                                .or(sh.index_value.as_ref());
                            if let Some(dst) = dst {
                                for src in types.get(&p.value.node_id()).into_iter().flatten() {
                                    self.observe_dict_flow(src, dst, work);
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn observe_array_dict_flow(
        &self,
        arr: &ArrayExpression<'a>,
        types: &HashMap<NodeId, Vec<Ty>>,
        work: &mut KeyLogWork,
    ) {
        let Some(arr_tys) = types.get(&arr.node_id()) else { return };
        for at in arr_tys {
            match at.inner() {
                Ty::Array(elem) | Ty::ArrayMin(elem, _) => {
                    for el in &arr.elements {
                        match el {
                            ArrayExpressionElement::SpreadElement(sp) => {
                                for src in types.get(&sp.argument.node_id()).into_iter().flatten() {
                                    self.observe_dict_flow(src, at, work);
                                }
                            }
                            _ => {
                                if let Some(expr) = el.as_expression() {
                                    for src in types.get(&expr.node_id()).into_iter().flatten() {
                                        self.observe_dict_flow(src, elem, work);
                                    }
                                }
                            }
                        }
                    }
                }
                Ty::Tuple(items) => {
                    for (i, el) in arr.elements.iter().enumerate() {
                        if let Some(expr) = el.as_expression()
                            && let Some(dst) = items.get(i)
                        {
                            for src in types.get(&expr.node_id()).into_iter().flatten() {
                                self.observe_dict_flow(src, dst, work);
                            }
                        }
                    }
                }
                Ty::OpenTuple(ot) => {
                    for (i, el) in arr.elements.iter().enumerate() {
                        if let Some(expr) = el.as_expression() {
                            let dst = ot.head.get(i).unwrap_or(&ot.rest);
                            for src in types.get(&expr.node_id()).into_iter().flatten() {
                                self.observe_dict_flow(src, dst, work);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn class_keys_for(&self, c: &Class<'a>, ctx: &KeyLogCtx) -> Vec<String> {
        let mut keys = ctx.class_by_node.get(&c.node_id()).cloned().unwrap_or_default();
        if let Some(id) = &c.id
            && let Some(key) = self.a.class_scope[self.file as usize].get(id.name.as_str())
            && !keys.contains(key)
        {
            keys.push(key.clone());
        }
        keys
    }

    fn observe_return_dict_flow(
        &self,
        local_id: oxc_syntax::node::NodeId,
        arg_node: NodeId,
        ctx: &KeyLogCtx,
        work: &mut KeyLogWork,
    ) {
        let Some(srcs) = ctx.types.get(&arg_node) else { return };
        let mut rets: Vec<Ty> = Vec::new();
        let mut ancestors = self.sem().nodes().ancestor_kinds(local_id);
        while let Some(kind) = ancestors.next() {
            match kind {
                AstKind::ArrowFunctionExpression(af) => {
                    rets.extend(ctx.fn_rets.get(&af.node_id()).into_iter().flatten().cloned());
                    for t in ctx.types.get(&af.node_id()).into_iter().flatten() {
                        if let Ty::Fn(sig) = t.inner() {
                            let ret = if af.r#async {
                                match sig.ret.inner() {
                                    Ty::Promise(inner) => (**inner).clone(),
                                    _ => sig.ret.clone(),
                                }
                            } else {
                                sig.ret.clone()
                            };
                            rets.push(ret);
                        }
                    }
                    break;
                }
                AstKind::Function(f) => {
                    rets.extend(ctx.fn_rets.get(&f.node_id()).into_iter().flatten().cloned());
                    for t in ctx.types.get(&f.node_id()).into_iter().flatten() {
                        if let Ty::Fn(sig) = t.inner() {
                            let ret = if f.r#async {
                                match sig.ret.inner() {
                                    Ty::Promise(inner) => (**inner).clone(),
                                    _ => sig.ret.clone(),
                                }
                            } else {
                                sig.ret.clone()
                            };
                            rets.push(ret);
                        }
                    }
                    if let Some(id) = &f.id
                        && let Some(key) = self.a.fn_scope[self.file as usize].get(id.name.as_str())
                        && let Some(sig) = self.a.fns.get(key)
                    {
                        rets.push(sig.ret.clone());
                    }
                    if let Some(AstKind::MethodDefinition(m)) = ancestors.next() {
                        rets.extend(ctx.fn_rets.get(&m.node_id()).into_iter().flatten().cloned());
                        if let Some(mname) = self.resolved_key_name(&m.key) {
                            for anc in ancestors {
                                if let AstKind::Class(cls) = anc {
                                    for ckey in self.class_keys_for(cls, ctx) {
                                        if let Some(ci) = self.a.classes.get(&ckey) {
                                            if m.r#static {
                                                let map = match m.kind {
                                                    MethodDefinitionKind::Get => &ci.static_getters,
                                                    _ => &ci.static_methods,
                                                };
                                                if let Some(fkey) = map.get(&mname)
                                                    && let Some(sig) = self.a.fns.get(fkey)
                                                {
                                                    rets.push(sig.ret.clone());
                                                }
                                            } else {
                                                let map = match m.kind {
                                                    MethodDefinitionKind::Get => &ci.getters,
                                                    _ => &ci.methods,
                                                };
                                                if let Some(sig) = map.get(&mname) {
                                                    rets.push(sig.ret.clone());
                                                }
                                            }
                                        }
                                    }
                                    break;
                                }
                            }
                        }
                    }
                    break;
                }
                _ => {}
            }
        }
        for src in srcs {
            for dst in &rets {
                self.observe_dict_flow(src, dst, work);
            }
        }
    }

    fn observe_class_prop_dict_flow(
        &self,
        local_id: oxc_syntax::node::NodeId,
        name: &str,
        is_static: bool,
        val_node: NodeId,
        ctx: &KeyLogCtx,
        work: &mut KeyLogWork,
    ) {
        let Some(srcs) = ctx.types.get(&val_node) else { return };
        for anc in self.sem().nodes().ancestor_kinds(local_id) {
            if let AstKind::Class(cls) = anc {
                for ckey in self.class_keys_for(cls, ctx) {
                    if let Some(ci) = self.a.classes.get(&ckey) {
                        let fields = if is_static { &ci.statics } else { &ci.fields };
                        if let Some(f) = fields.iter().find(|f| f.name == name) {
                            for src in srcs {
                                self.observe_dict_flow(src, &f.ty, work);
                            }
                        }
                    }
                }
                break;
            }
        }
    }

    fn mark_node_open(&self, node: NodeId, types: &HashMap<NodeId, Vec<Ty>>, work: &mut KeyLogWork) {
        for t in types.get(&node).into_iter().flatten() {
            for s in self.layouts_of(t) {
                work.mark_open(s);
            }
        }
    }

    fn mark_arg_open(
        &self,
        arg: &Argument<'a>,
        types: &HashMap<NodeId, Vec<Ty>>,
        work: &mut KeyLogWork,
    ) {
        match arg {
            Argument::SpreadElement(sp) => {
                for t in types.get(&sp.argument.node_id()).into_iter().flatten() {
                    match t.inner() {
                        Ty::Array(e) | Ty::ArrayMin(e, _) => {
                            for s in self.layouts_of(e) {
                                work.mark_open(s);
                            }
                        }
                        Ty::Tuple(items) => {
                            for item in items.iter() {
                                for s in self.layouts_of(item) {
                                    work.mark_open(s);
                                }
                            }
                        }
                        Ty::OpenTuple(o) => {
                            for item in o.head.iter() {
                                for s in self.layouts_of(item) {
                                    work.mark_open(s);
                                }
                            }
                            for s in self.layouts_of(&o.rest) {
                                work.mark_open(s);
                            }
                        }
                        _ => {
                            self.mark_deep_ty(t, work);
                        }
                    }
                }
            }
            _ => {
                if let Some(expr) = arg.as_expression() {
                    self.mark_node_open(expr.node_id(), types, work);
                }
            }
        }
    }

    fn mark_arg_deep(
        &self,
        arg: &Argument<'a>,
        types: &HashMap<NodeId, Vec<Ty>>,
        work: &mut KeyLogWork,
    ) {
        let node = match arg {
            Argument::SpreadElement(sp) => Some(sp.argument.node_id()),
            _ => arg.as_expression().map(|e| e.node_id()),
        };
        if let Some(node) = node {
            for t in types.get(&node).into_iter().flatten() {
                self.mark_deep_ty(t, work);
            }
        }
    }

    /// Recursively mark every shape reachable through `t` as deep-observed
    /// (both key order and excess properties may be observed). Returns `true`
    /// if any shape's `obs_deep` bit flipped from `false` to `true`.
    fn mark_deep_ty(&self, t: &Ty, work: &mut KeyLogWork) -> bool {
        let mut changed = false;
        match t.inner() {
            Ty::Shape(i) => {
                let idx = *i as usize;
                if idx < work.obs_deep.len() && !work.obs_deep[idx] {
                    work.obs_deep[idx] = true;
                    work.mark_open(*i);
                    changed = true;
                    let fields: Vec<Ty> =
                        self.a.shapes[idx].fields.iter().map(|f| f.ty.clone()).collect();
                    let idx_ty = self.a.shapes[idx].index_value.clone();
                    for ft in &fields {
                        changed |= self.mark_deep_ty(ft, work);
                    }
                    if let Some(iv) = &idx_ty {
                        changed |= self.mark_deep_ty(iv, work);
                    }
                }
            }
            Ty::Class(c) => {
                if work.seen_deep_classes.insert(c.clone())
                    && let Some(ci) = self.a.classes.get(c)
                {
                    let fields: Vec<Ty> = ci.fields.iter().map(|f| f.ty.clone()).collect();
                    let idx_ty = ci.index_value.clone();
                    let base = ci.base.clone();
                    for ft in &fields {
                        changed |= self.mark_deep_ty(ft, work);
                    }
                    if let Some(iv) = &idx_ty {
                        changed |= self.mark_deep_ty(iv, work);
                    }
                    if let Some(b) = base {
                        changed |= self.mark_deep_ty(&Ty::Class(b), work);
                    }
                }
            }
            Ty::Array(e)
            | Ty::ArrayMin(e, _)
            | Ty::Dict(e)
            | Ty::Set(e)
            | Ty::Promise(e)
            | Ty::Iter(e)
            | Ty::RowIter(e)
            | Ty::PgStatement(e)
            | Ty::Statement(e)
            | Ty::AsyncGen(e)
            | Ty::AsyncLocalStorage(e)
            | Ty::PortEvent(e)
            | Ty::ReadableStream(e)
            | Ty::StreamReader(e)
            | Ty::StreamController(e)
            | Ty::WritableStream(e)
            | Ty::StreamWriter(e)
            | Ty::TransformController(e)
            | Ty::Awaitable(e)
            | Ty::Group(e) => {
                changed |= self.mark_deep_ty(e, work);
            }
            Ty::Map(a, b)
            | Ty::Worker(a, b)
            | Ty::MessagePort(a, b)
            | Ty::MessageChannel(a, b)
            | Ty::TransformStream(a, b)
            | Ty::Indexed { object: a, value: b } => {
                changed |= self.mark_deep_ty(a, work);
                changed |= self.mark_deep_ty(b, work);
            }
            Ty::Gen(a, b, c) => {
                changed |= self.mark_deep_ty(a, work);
                changed |= self.mark_deep_ty(b, work);
                changed |= self.mark_deep_ty(c, work);
            }
            Ty::Tuple(items) => {
                for item in items.iter() {
                    changed |= self.mark_deep_ty(item, work);
                }
            }
            Ty::OpenTuple(o) => {
                changed |= self.mark_deep_ty(&o.array, work);
                for h in o.head.iter() {
                    changed |= self.mark_deep_ty(h, work);
                }
                changed |= self.mark_deep_ty(&o.rest, work);
            }
            Ty::Union(u) => {
                if work.seen_deep_unions.insert(*u)
                    && let Some(un) = self.a.unions.get(*u as usize)
                {
                    let owners: Vec<_> = un.members.iter().map(|(_, o)| o.clone()).collect();
                    for o in owners {
                        match o {
                            crate::mir::FieldOwner::Shape(i) => {
                                changed |= self.mark_deep_ty(&Ty::Shape(i), work);
                            }
                            crate::mir::FieldOwner::Class(c) => {
                                changed |= self.mark_deep_ty(&Ty::Class(c), work);
                            }
                            _ => {}
                        }
                    }
                }
            }
            Ty::Sum(u) => {
                if work.seen_deep_sums.insert(*u)
                    && let Some(sum) = self.a.sums.get(*u as usize)
                {
                    let members = sum.members.clone();
                    for m in &members {
                        changed |= self.mark_deep_ty(m, work);
                    }
                }
            }
            Ty::Fn(sig) => {
                if let Some(props) = sig.properties {
                    changed |= self.mark_deep_ty(&Ty::Shape(props), work);
                }
            }
            _ => {}
        }
        changed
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
    fn read_layouts(&self, t: &Ty, marks: &mut Vec<u32>, seen: &mut HashSet<u32>) {
        match t.inner() {
            Ty::Shape(i) => {
                if !seen.insert(*i) {
                    return;
                }
                marks.push(*i);
                for f in &self.a.shapes[*i as usize].fields {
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

/// Propagate `obs_deep`, `obs_open`, and `obs_order` one step across copy
/// edges (copy -> source), twin groups (bidirectional), and widening edges
/// (narrow -> wide). Returns `true` if any bit flipped.
fn propagate_observations(
    edges: &[(u32, u32)],
    unique_twins: &[std::sync::Arc<[u32]>],
    widened_entries: &[(u32, std::sync::Arc<[u32]>)],
    obs_deep: &mut [bool],
    obs_open: &mut [bool],
    obs_order: &mut [bool],
) -> bool {
    let mut changed = false;
    for &(source, copy) in edges {
        let (s, c) = (source as usize, copy as usize);
        if s >= obs_order.len() || c >= obs_order.len() {
            continue;
        }
        if obs_deep[c] && !obs_deep[s] {
            obs_deep[s] = true;
            changed = true;
        }
        if obs_open[c] && !obs_open[s] {
            obs_open[s] = true;
            obs_order[s] = true;
            changed = true;
        }
        if obs_order[c] && !obs_order[s] {
            obs_order[s] = true;
            changed = true;
        }
    }
    for group in unique_twins {
        let any_deep = group.iter().any(|&i| obs_deep.get(i as usize).copied().unwrap_or(false));
        let any_open =
            any_deep || group.iter().any(|&i| obs_open.get(i as usize).copied().unwrap_or(false));
        let any_order =
            any_open || group.iter().any(|&i| obs_order.get(i as usize).copied().unwrap_or(false));
        if !any_order {
            continue;
        }
        for &i in group.iter() {
            let idx = i as usize;
            if idx >= obs_order.len() {
                continue;
            }
            if any_deep && !obs_deep[idx] {
                obs_deep[idx] = true;
                changed = true;
            }
            if any_open && !obs_open[idx] {
                obs_open[idx] = true;
                changed = true;
            }
            if any_order && !obs_order[idx] {
                obs_order[idx] = true;
                changed = true;
            }
        }
    }
    for (narrow, wides) in widened_entries {
        let n = *narrow as usize;
        if n >= obs_order.len() {
            continue;
        }
        let n_deep = obs_deep[n];
        let n_open = n_deep || obs_open[n];
        let n_order = n_open || obs_order[n];
        if !n_order {
            continue;
        }
        for &w in wides.iter() {
            let idx = w as usize;
            if idx >= obs_order.len() {
                continue;
            }
            if n_deep && !obs_deep[idx] {
                obs_deep[idx] = true;
                changed = true;
            }
            if n_open && !obs_open[idx] {
                obs_open[idx] = true;
                changed = true;
            }
            if n_order && !obs_order[idx] {
                obs_order[idx] = true;
                changed = true;
            }
        }
    }
    changed
}

/// Recompute `spread_orders` and rest-pattern `key_orders` to a fixed point
/// after all bodies have been typed and every layout's `key_orders` is final.
fn settle_spread_and_rest_orders(
    shapes: &mut [Shape],
    spread_orders: &mut HashMap<NodeId, (u32, Vec<Vec<String>>)>,
    spread_items: &[SpreadRefreshItem],
    rest_edges: &[(u32, u32)],
) {
    for _ in 0..64 {
        let mut changed = false;
        for item in spread_items {
            let Some((at, orders)) = item.entries.iter().enumerate().find_map(|(i, entry)| {
                let SpreadEntry::Shape(si) = entry else { return None };
                shapes
                    .get(*si as usize)
                    .filter(|sh| sh.key_orders.len() > 1)
                    .map(|sh| (i, sh.key_orders.clone()))
            }) else {
                continue;
            };
            let variants: Vec<Vec<String>> = orders
                .iter()
                .map(|order| {
                    let mut names: Vec<String> = Vec::new();
                    for (i, entry) in item.entries.iter().enumerate() {
                        let slice: &[String] = if i == at {
                            order
                        } else {
                            match entry {
                                SpreadEntry::Shape(_) => &item.entry_names[i],
                                SpreadEntry::Static(ns) => ns,
                            }
                        };
                        for n in slice {
                            if !names.contains(n) {
                                names.push(n.clone());
                            }
                        }
                    }
                    super::decl::js_key_order(names)
                })
                .collect();
            for &target in &item.targets {
                let Some(sh) = shapes.get_mut(target as usize) else { continue };
                let prev_written = sh.written_keys.len();
                let prev_orders = sh.key_orders.len();
                for order in &variants {
                    super::decl::record_key_order(sh, order.clone(), true);
                }
                if sh.written_keys.len() != prev_written || sh.key_orders.len() != prev_orders {
                    changed = true;
                }
            }
            let entry_changed = spread_orders
                .get(&item.node)
                .is_none_or(|(prev_at, prev_orders)| *prev_at as usize != at || prev_orders != &variants);
            if entry_changed {
                spread_orders.insert(item.node, (at as u32, variants));
                changed = true;
            }
        }
        for &(source, rest) in rest_edges {
            let Some(orders) = shapes
                .get(source as usize)
                .filter(|sh| sh.key_orders.len() > 1)
                .map(|sh| sh.key_orders.clone())
            else {
                continue;
            };
            let Some(rsh) = shapes.get_mut(rest as usize) else { continue };
            let prev_written = rsh.written_keys.len();
            let prev_orders = rsh.key_orders.len();
            for order in orders {
                let left: Vec<String> = order
                    .into_iter()
                    .filter(|n| rsh.field(n).is_some() || rsh.accessed(n).is_some())
                    .collect();
                super::decl::record_key_order(rsh, left, true);
            }
            if rsh.written_keys.len() != prev_written || rsh.key_orders.len() != prev_orders {
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
}

/// Mark every shape in `src` that flows into a `Ty::Dict(_)` position in `dst`
/// as open-observed (`obs_open` + `obs_order`), since widening a layout into a
/// record copies both declared and overflow properties in insertion order.
fn observe_dict_flow_in(
    a: &Analysis,
    src: &Ty,
    dst: &Ty,
    obs_open: &mut [bool],
    obs_order: &mut [bool],
    depth: usize,
) {
    if depth >= 12 {
        return;
    }
    let (s_inner, d_inner) = (src.inner(), dst.inner());
    if s_inner == d_inner {
        return;
    }
    match (s_inner, d_inner) {
        (Ty::Sum(u), _) => {
            if let Some(sum) = a.sums.get(*u as usize) {
                for m in &sum.members {
                    observe_dict_flow_in(a, m, dst, obs_open, obs_order, depth + 1);
                }
            }
        }
        (Ty::Union(u), _) => {
            if let Some(un) = a.unions.get(*u as usize) {
                for (_, owner) in &un.members {
                    if let crate::mir::FieldOwner::Shape(i) = owner {
                        observe_dict_flow_in(a, &Ty::Shape(*i), dst, obs_open, obs_order, depth + 1);
                    }
                }
            }
        }
        (Ty::Indexed { object, .. }, Ty::Dict(_)) => {
            observe_dict_flow_in(a, object, dst, obs_open, obs_order, depth + 1);
        }
        (_, Ty::Sum(u)) => {
            if let Some(sum) = a.sums.get(*u as usize)
                && !sum.members.iter().any(|m| m.inner() == s_inner)
            {
                for m in &sum.members {
                    observe_dict_flow_in(a, src, m, obs_open, obs_order, depth + 1);
                }
            }
        }
        (_, Ty::Indexed { object, value }) => {
            observe_dict_flow_in(a, src, object, obs_open, obs_order, depth + 1);
            if let Ty::Shape(si) = s_inner
                && let Some(sh) = a.shapes.get(*si as usize)
            {
                for f in &sh.fields {
                    observe_dict_flow_in(a, &f.ty, value, obs_open, obs_order, depth + 1);
                }
            }
        }
        (Ty::Shape(si), Ty::Dict(dv)) => {
            let idx = *si as usize;
            if idx < obs_open.len() {
                obs_open[idx] = true;
            }
            if idx < obs_order.len() {
                obs_order[idx] = true;
            }
            if let Some(sh) = a.shapes.get(idx) {
                for f in &sh.fields {
                    observe_dict_flow_in(a, &f.ty, dv, obs_open, obs_order, depth + 1);
                }
                if let Some(iv) = &sh.index_value {
                    observe_dict_flow_in(a, iv, dv, obs_open, obs_order, depth + 1);
                }
            }
        }
        (Ty::Dict(sv), Ty::Dict(dv))
        | (Ty::Array(sv) | Ty::ArrayMin(sv, _), Ty::Array(dv) | Ty::ArrayMin(dv, _))
        | (Ty::Promise(sv), Ty::Promise(dv))
        | (Ty::Set(sv), Ty::Set(dv))
        | (Ty::Iter(sv), Ty::Iter(dv)) => {
            observe_dict_flow_in(a, sv, dv, obs_open, obs_order, depth + 1);
        }
        (Ty::Map(sk, sv), Ty::Map(dk, dv)) => {
            observe_dict_flow_in(a, sk, dk, obs_open, obs_order, depth + 1);
            observe_dict_flow_in(a, sv, dv, obs_open, obs_order, depth + 1);
        }
        (Ty::Tuple(ss), Ty::Tuple(ds)) => {
            for (s, d) in ss.iter().zip(ds.iter()) {
                observe_dict_flow_in(a, s, d, obs_open, obs_order, depth + 1);
            }
        }
        (Ty::Tuple(ss), Ty::Array(de) | Ty::ArrayMin(de, _)) => {
            for s in ss.iter() {
                observe_dict_flow_in(a, s, de, obs_open, obs_order, depth + 1);
            }
        }
        (Ty::OpenTuple(so), Ty::Array(de) | Ty::ArrayMin(de, _)) => {
            for h in so.head.iter() {
                observe_dict_flow_in(a, h, de, obs_open, obs_order, depth + 1);
            }
            observe_dict_flow_in(a, &so.rest, de, obs_open, obs_order, depth + 1);
        }
        (Ty::Shape(ss), Ty::Shape(ds) | Ty::Iface(ds)) => {
            if let (Some(ssh), Some(dsh)) = (a.shapes.get(*ss as usize), a.shapes.get(*ds as usize)) {
                for df in &dsh.fields {
                    if let Some((_, sf)) = ssh.field(&df.name) {
                        observe_dict_flow_in(a, &sf.ty, &df.ty, obs_open, obs_order, depth + 1);
                    }
                }
                if let Some(div) = &dsh.index_value {
                    for sf in &ssh.fields {
                        if dsh.field(&sf.name).is_none() {
                            observe_dict_flow_in(a, &sf.ty, div, obs_open, obs_order, depth + 1);
                        }
                    }
                    if let Some(siv) = &ssh.index_value {
                        observe_dict_flow_in(a, siv, div, obs_open, obs_order, depth + 1);
                    }
                }
            }
        }
        _ => {}
    }
}

/// Gate layouts read out of `unknown` (`order_reads` and `described` fn params):
/// only mark as `open` when excess properties can be observed, and only mark as
/// `ordered` when key order can be observed.
fn gate_read_candidates(
    read_candidates: &[u32],
    obs_open: &[bool],
    obs_order: &[bool],
    opens: &mut Vec<u32>,
    marks: &mut Vec<u32>,
) {
    for &s in read_candidates {
        let idx = s as usize;
        if obs_open.get(idx).copied().unwrap_or(false) {
            opens.push(s);
        } else if obs_order.get(idx).copied().unwrap_or(false) {
            marks.push(s);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gate_read_candidates_skips_unobserved_and_propagates_through_edges_twins_and_widening() {
        // Shapes:
        // 0: unobserved shape read from unknown -> stays closed & unordered
        // 1: order-only observed copy target; 2 -> 1 copy edge -> 2 gets ordered only
        // 3: narrow supertype observed open; widens to 4 -> 4 gets open (+ ordered)
        // 5 & 6: twin group where 5 is observed deep -> 6 gets deep + open + ordered
        let edges = vec![(2, 1)];
        let twins: Vec<std::sync::Arc<[u32]>> = vec![std::sync::Arc::from([5, 6])];
        let widened: Vec<(u32, std::sync::Arc<[u32]>)> = vec![(3, std::sync::Arc::from([4]))];
        let mut obs_deep = vec![false; 7];
        let mut obs_open = vec![false; 7];
        let mut obs_order = vec![false; 7];
        obs_order[1] = true;
        obs_open[3] = true;
        obs_order[3] = true;
        obs_deep[5] = true;
        obs_open[5] = true;
        obs_order[5] = true;

        while propagate_observations(
            &edges,
            &twins,
            &widened,
            &mut obs_deep,
            &mut obs_open,
            &mut obs_order,
        ) {}

        let read_candidates = vec![0, 2, 4, 6];
        let mut opens = Vec::new();
        let mut marks = Vec::new();
        gate_read_candidates(&read_candidates, &obs_open, &obs_order, &mut opens, &mut marks);

        // Shape 0 is unobserved: neither open nor ordered.
        assert!(!opens.contains(&0) && !marks.contains(&0));
        // Shape 2 flows into order-observed copy 1: ordered only, not open.
        assert!(!opens.contains(&2) && marks.contains(&2));
        // Shape 4 widens into open-observed narrow 3: open.
        assert!(opens.contains(&4));
        // Shape 6 is a twin of deep-observed 5: open (and deep).
        assert!(obs_deep[6]);
        assert!(opens.contains(&6));
    }

    #[test]
    fn observe_dict_flow_marks_shapes_flowing_into_dict() {
        let mut a = Analysis::default();
        let make_shape = |fields: Vec<(&str, Ty)>| Shape {
            fields: fields
                .into_iter()
                .map(|(name, ty)| Field {
                    name: name.to_string(),
                    ty,
                    repr: Repr::F64,
                    optional: false,
                })
                .collect(),
            ..Default::default()
        };
        // 0: Loose -> direct flow into Record<string, unknown>
        // 1: Optional Loose -> Opt(Shape(1)) into Record<string, unknown>
        // 2: Sum member -> Sum([Shape(2), Str]) into Record<string, unknown>
        // 3: Array element -> Shape(3)[] into Record<string, unknown>[]
        // 4: Inner shape inside Shape(5) flowing into Record<string, Record<string, unknown>>
        // 5: Outer shape with field `inner: Shape(4)`
        // 6: Unrelated shape flowing into Shape(7) (must NOT be marked open)
        // 7: Target shape with plain fields
        a.shapes.push(make_shape(vec![("id", Ty::Num)]));
        a.shapes.push(make_shape(vec![("id", Ty::Num)]));
        a.shapes.push(make_shape(vec![("id", Ty::Num)]));
        a.shapes.push(make_shape(vec![("id", Ty::Num)]));
        a.shapes.push(make_shape(vec![("k", Ty::Str)]));
        a.shapes.push(make_shape(vec![("inner", Ty::Shape(4))]));
        a.shapes.push(make_shape(vec![("a", Ty::Num)]));
        a.shapes.push(make_shape(vec![("a", Ty::Num), ("b", Ty::Str)]));
        a.sums.push(SumInfo { members: vec![Ty::Shape(2), Ty::Str] });
        a.sums.push(SumInfo { members: vec![Ty::Dict(Arc::new(Ty::Unknown)), Ty::Str] });

        let mut obs_open = vec![false; a.shapes.len()];
        let mut obs_order = vec![false; a.shapes.len()];
        let dict_unknown = Ty::Dict(Arc::new(Ty::Unknown));
        let dict_dict = Ty::Dict(Arc::new(dict_unknown.clone()));

        observe_dict_flow_in(&a, &Ty::Shape(0), &dict_unknown, &mut obs_open, &mut obs_order, 0);
        observe_dict_flow_in(&a, &Ty::Shape(1).opt(), &Ty::Sum(1), &mut obs_open, &mut obs_order, 0);
        observe_dict_flow_in(&a, &Ty::Sum(0), &dict_unknown, &mut obs_open, &mut obs_order, 0);
        observe_dict_flow_in(
            &a,
            &Ty::Array(Arc::new(Ty::Shape(3))),
            &Ty::Array(Arc::new(dict_unknown)),
            &mut obs_open,
            &mut obs_order,
            0,
        );
        observe_dict_flow_in(&a, &Ty::Shape(5), &dict_dict, &mut obs_open, &mut obs_order, 0);
        observe_dict_flow_in(&a, &Ty::Shape(6), &Ty::Shape(7), &mut obs_open, &mut obs_order, 0);

        for idx in 0..=5 {
            assert!(obs_open[idx], "shape {idx} should be marked obs_open");
            assert!(obs_order[idx], "shape {idx} should be marked obs_order");
        }
        assert!(!obs_open[6] && !obs_order[6], "shape 6 should stay unobserved");
        assert!(!obs_open[7] && !obs_order[7], "shape 7 should stay unobserved");
    }

    #[test]
    fn settle_spread_and_rest_orders_refreshes_stale_and_chained_spreads() {
        let make_shape = |names: &[&str]| Shape {
            fields: names
                .iter()
                .map(|n| Field {
                    name: (*n).to_string(),
                    ty: Ty::Num,
                    repr: Repr::F64,
                    optional: false,
                })
                .collect(),
            ..Default::default()
        };
        // Shape 0 (Point): initially had 2 orders, then gained a 3rd later in the file.
        // Shape 1 (copy1 = { ...p }): recorded stale 2-order spread snapshot.
        // Shape 2 (copy2 = { ...copy1, w: 1 }): chained spread from copy1.
        // Shape 3 (rest = const { x, ...rest } = p): rest shape with fields y, z.
        let mut shapes = vec![
            make_shape(&["x", "y", "z"]),
            make_shape(&["x", "y", "z"]),
            make_shape(&["x", "y", "z", "w"]),
            make_shape(&["y", "z"]),
        ];
        super::decl::record_key_order(&mut shapes[0], vec!["x".into(), "y".into(), "z".into()], true);
        super::decl::record_key_order(&mut shapes[0], vec!["z".into(), "y".into(), "x".into()], true);
        // Simulate stale mid-pass snapshot when Point only had 2 orders.
        let node1 = NodeId::from_usize(10);
        let node2 = NodeId::from_usize(20);
        let mut spread_orders: HashMap<NodeId, (u32, Vec<Vec<String>>)> = HashMap::default();
        spread_orders.insert(
            node1,
            (
                0,
                vec![
                    vec!["x".into(), "y".into(), "z".into()],
                    vec!["z".into(), "y".into(), "x".into()],
                ],
            ),
        );
        // Later in the file, Point gains a 3rd order.
        super::decl::record_key_order(&mut shapes[0], vec!["y".into(), "z".into(), "x".into()], true);
        assert_eq!(shapes[0].key_orders.len(), 3);

        let spread_items = vec![
            SpreadRefreshItem {
                node: node1,
                targets: vec![1],
                entries: vec![SpreadEntry::Shape(0)],
                entry_names: vec![vec!["x".into(), "y".into(), "z".into()]],
            },
            SpreadRefreshItem {
                node: node2,
                targets: vec![2],
                entries: vec![SpreadEntry::Shape(1), SpreadEntry::Static(vec!["w".into()])],
                entry_names: vec![vec!["x".into(), "y".into(), "z".into()], vec!["w".into()]],
            },
        ];
        let rest_edges = vec![(0, 3)];

        settle_spread_and_rest_orders(&mut shapes, &mut spread_orders, &spread_items, &rest_edges);

        // Both spread_orders entries now match their source's full 3 key_orders.
        assert_eq!(spread_orders[&node1].0, 0);
        assert_eq!(spread_orders[&node1].1.len(), 3);
        assert_eq!(shapes[1].key_orders.len(), 3);

        assert_eq!(spread_orders[&node2].0, 0);
        assert_eq!(spread_orders[&node2].1.len(), 3);
        assert_eq!(shapes[2].key_orders.len(), 3);
        assert!(shapes[2]
            .written_keys
            .contains(&vec!["y".into(), "z".into(), "x".into(), "w".into()]));

        // Rest shape has both distinct remaining orders of [y, z].
        assert_eq!(shapes[3].key_orders.len(), 2);
    }
}
