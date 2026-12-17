//! Post-DCE compaction of runtime layout IDs (`LayoutMap`) and described-value
//! type IDs (`DescMap`).
//!
//! Before DCE, `Analysis::layout_id` spans every shape and class parsed across
//! the whole program (100k+ shapes on large codebases like `tsc.ts`), and
//! `described_types` contains holes for dead descriptors. After DCE, this pass:
//!
//! 1. Compacts live descriptor types into a dense `DescMap` (`0..D-1`),
//!    preserving the exact relative order of `described_types()` so monotonic
//!    `DescId >= threshold` fresh-descriptor checks remain valid.
//! 2. Assigns priority-banded compact layout IDs (`LayoutMap`, starting at `1`,
//!    with `0` reserved):
//!    - Band 1A: live classes (and their ancestors) in deterministic DFS
//!      pre-order so `class_id_range(base)` stays a contiguous `[lo, hi]`.
//!    - Band 1B: shapes appearing in `DescMap`, `witnesses`, or `views` (plus
//!      their live widened shapes and layout-twin representatives).
//!    - Band 1C: `closure_lid` (1 reserved slot at the end of Band 1 so inline
//!      closure descriptors keep `tsi_layout_to_desc` compact).
//!    - Band 2: all remaining live shapes.
//! 3. Rewrites `UnionIndex` and `DescId` switches/comparisons in `bodies` and
//!    non-view `ViewArm::id` entries in `views` in-place, dropping dead arms
//!    and clearing newly unreachable blocks.

use std::collections::{BTreeMap, BTreeSet};

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use crate::infer::{Analysis, Infer};
use crate::mir::{
    BinOp, Body, Callee, Const, DescAsk, EnvSlot, FieldOwner, FrameSlot, LocalId, Operand, Place,
    RValue, StmtKind, Term, ViewArm, WitnessTable,
};
use crate::ty::{FunctionKind, Ty};

/// Compact post-DCE mapping from live classes, shapes, tuples, and closures to
/// dense runtime header layout IDs (`1..count`).
#[derive(Clone, Debug, Default)]
pub struct LayoutMap {
    /// Old `Analysis::layout_id` -> new compact `lid`, or `u32::MAX` if dead.
    pub old_to_new: Vec<u32>,
    pub class_ids: HashMap<String, u32>,
    pub class_subtree: HashMap<String, (u32, u32)>,
    pub shape_ids: HashMap<u32, u32>,
    pub closure_lid: Option<u32>,
    /// Total IDs allocated (next free ID for cyclic `Env`/`Frame`). Always >= 1.
    pub count: u32,
}

impl LayoutMap {
    /// Identity layout map mirroring uncompacted `Analysis::layout_id` numbering.
    pub fn identity(a: &Analysis) -> Self {
        let shape_count = a.shapes.len() as u32;
        let total = a.layout_ids();
        let old_to_new: Vec<u32> = (0..total).collect();
        let mut shape_ids: HashMap<u32, u32> = HashMap::default();
        shape_ids.reserve(a.shapes.len());
        for s in 0..shape_count {
            shape_ids.insert(s, s);
        }
        let mut class_ids: HashMap<String, u32> = HashMap::default();
        class_ids.reserve(a.union_class_ids.len());
        for (c, &k) in &a.union_class_ids {
            class_ids.insert(c.clone(), shape_count + k);
        }
        let mut class_subtree: HashMap<String, (u32, u32)> = HashMap::default();
        class_subtree.reserve(a.class_subtree.len());
        for (c, &(lo, hi)) in &a.class_subtree {
            class_subtree.insert(c.clone(), (shape_count + lo, shape_count + hi));
        }
        Self {
            old_to_new,
            class_ids,
            class_subtree,
            shape_ids,
            closure_lid: None,
            count: total.max(1),
        }
    }

    pub fn layout_id(&self, owner: &FieldOwner) -> Option<u32> {
        match owner {
            FieldOwner::Class(c) => self.class_ids.get(c).copied(),
            FieldOwner::Shape(s) | FieldOwner::Tuple(s) => self.shape_ids.get(s).copied(),
            FieldOwner::Closure => self.closure_lid,
            _ => None,
        }
    }

    pub fn class_id_range(&self, class: &str) -> Option<(u32, u32)> {
        self.class_subtree.get(class).copied()
    }

    pub fn layout_ids(&self) -> u32 {
        self.count
    }
}

/// Compact post-DCE descriptor table (`0..desc_types.len()`).
#[derive(Clone, Debug, Default)]
pub struct DescMap {
    /// Compact dense list of live descriptor types (`new_did` = index).
    pub desc_types: Vec<Ty>,
    /// Old `desc_id` -> new compact `desc_id`, or `u32::MAX` if dead.
    pub old_to_new: Vec<u32>,
}

/// Compact layout IDs and descriptor IDs after DCE and rewrite MIR `bodies`
/// and `views` (`!arm.is_view` `ViewArm::id`) in-place.
#[expect(clippy::too_many_arguments)]
pub fn compact_post_dce(
    bodies: &mut [Body],
    a: &Analysis,
    witnesses: &BTreeMap<String, WitnessTable>,
    views: &mut BTreeMap<u32, Vec<ViewArm>>,
    envs: &[Vec<EnvSlot>],
    frames: &[Vec<FrameSlot>],
    live_classes: &HashSet<String>,
    live_shapes: &HashSet<u32>,
    live_descs: &mut HashSet<Ty>,
    builder_fresh_descs: &[Ty],
) -> (LayoutMap, DescMap) {
    let desc_map = build_desc_map(
        bodies,
        a,
        witnesses,
        views,
        live_classes,
        live_shapes,
        live_descs,
        builder_fresh_descs,
    );
    let layout_map = build_layout_map(
        bodies,
        a,
        witnesses,
        views,
        envs,
        frames,
        live_classes,
        live_shapes,
        &desc_map,
    );
    rewrite_views(views, &layout_map);
    rewrite_bodies(bodies, &layout_map, &desc_map);
    (layout_map, desc_map)
}

fn reaches_runtime_helper(bodies: &[Body], want: impl Fn(&str) -> bool) -> bool {
    bodies.iter().any(|body| {
        body.blocks.iter().any(|blk| {
            blk.stmts
                .iter()
                .filter_map(|s| match &s.kind {
                    StmtKind::Assign(_, RValue::Call { func: Callee::Runtime(n), .. })
                    | StmtKind::Eval(RValue::Call { func: Callee::Runtime(n), .. }) => Some(*n),
                    _ => None,
                })
                .chain(match &blk.term {
                    Term::Call { func: Callee::Runtime(n), .. } => Some(*n),
                    _ => None,
                })
                .any(&want)
        })
    })
}

fn is_non_native_class(a: &Analysis, c: &str) -> bool {
    a.classes.get(c).is_some_and(|ci| ci.native.is_none()) && Infer::native_of(a, c).is_none()
}

fn transitive_widened_live(a: &Analysis, shape: u32, live_shapes: &HashSet<u32>) -> Vec<u32> {
    let mut out = Vec::new();
    let mut seen: HashSet<u32> = HashSet::default();
    let mut stack = vec![shape];
    seen.insert(shape);
    while let Some(cur) = stack.pop() {
        if live_shapes.contains(&cur) {
            out.push(cur);
        }
        if let Some(ws) = a.widened.get(&cur) {
            for &w in ws.iter() {
                if seen.insert(w) {
                    stack.push(w);
                }
            }
        }
    }
    out.sort_unstable();
    out
}

fn build_desc_map(
    bodies: &[Body],
    a: &Analysis,
    witnesses: &BTreeMap<String, WitnessTable>,
    views: &BTreeMap<u32, Vec<ViewArm>>,
    live_classes: &HashSet<String>,
    live_shapes: &HashSet<u32>,
    live_descs: &mut HashSet<Ty>,
    builder_fresh_descs: &[Ty],
) -> DescMap {
    // 1. Collect types observed directly in surviving MIR bodies, matching
    //    `emit::described_types()`.
    let mut seen: BTreeSet<Ty> = BTreeSet::new();
    let properties = reaches_runtime_helper(bodies, |name| name.starts_with("ts_function_property_"));
    for body in bodies {
        for blk in &body.blocks {
            for st in &blk.stmts {
                let rv = match &st.kind {
                    StmtKind::Assign(_, rv) | StmtKind::Eval(rv) => rv,
                    _ => continue,
                };
                if properties
                    && matches!(
                        rv,
                        RValue::Closure { function_kind: FunctionKind::Ordinary, .. }
                    )
                    && let StmtKind::Assign(Place::Local(local), _) = &st.kind
                {
                    seen.insert(body.ty_of(*local).clone());
                }
                if let RValue::SumNew { desc: Some(t), .. } = rv {
                    seen.insert(t.clone());
                }
            }
        }
    }

    // 2. Reconstruct `old_desc_types` in the exact index order of
    //    `emit::described_types()`: `Analysis::described_ids()`, then
    //    `builder_fresh_descs`, then `with_descendants(a, fresh)`.
    let mut old_desc_types = a.described_ids();
    let mut old_id_set: HashSet<Ty> = old_desc_types.iter().cloned().collect();
    for ty in builder_fresh_descs {
        if old_id_set.insert(ty.clone()) {
            old_desc_types.push(ty.clone());
        }
    }
    let fresh: Vec<Ty> = seen.iter().filter(|ty| !old_id_set.contains(*ty)).cloned().collect();
    for ty in crate::infer::with_descendants(a, fresh) {
        if old_id_set.insert(ty.clone()) {
            old_desc_types.push(ty);
        }
    }

    // 3. Sync `seen` (plus live descendants only — never dead classes) and
    //    `emit::ensure_iface_descs()` requirements into `live_descs` and
    //    `old_desc_types` so `DescMap` never drops a descriptor `emit.rs` needs.
    let mut extra_live: BTreeSet<Ty> = BTreeSet::new();
    for ty in &seen {
        extra_live.insert(ty.clone());
        if let Ty::Class(base) = ty {
            for sub in &a.class_order {
                if live_classes.contains(sub) && Infer::derives_from(a, sub, base) {
                    extra_live.insert(Ty::Class(sub.clone()));
                }
            }
        }
    }
    if !views.is_empty() {
        extra_live.insert(Ty::Undef);
    }
    for table in witnesses.values() {
        if !table.unwrapped {
            let recv = match table.receiver.inner() {
                Ty::Any => Ty::Unknown,
                other => other.clone(),
            };
            if !matches!(recv, Ty::Iface(_)) {
                extra_live.insert(recv);
            }
            continue;
        }
        match table.receiver.inner() {
            Ty::Class(base) => {
                if live_classes.contains(base) && is_non_native_class(a, base) {
                    extra_live.insert(Ty::Class(base.clone()));
                }
                for sub in &a.class_order {
                    if live_classes.contains(sub)
                        && Infer::derives_from(a, sub, base)
                        && is_non_native_class(a, sub)
                    {
                        extra_live.insert(Ty::Class(sub.clone()));
                    }
                }
            }
            Ty::Shape(s) => {
                for w in transitive_widened_live(a, *s, live_shapes) {
                    extra_live.insert(Ty::Shape(w));
                }
            }
            Ty::Fn(_) => {
                extra_live.insert(table.receiver.inner().clone());
            }
            _ => {}
        }
    }
    for ty in extra_live {
        live_descs.insert(ty.clone());
        if old_id_set.insert(ty.clone()) {
            old_desc_types.push(ty);
        }
    }

    // 4. Compact `old_desc_types` into dense `0..D-1`, preserving exact order.
    let mut desc_types: Vec<Ty> = Vec::new();
    let mut old_to_new: Vec<u32> = vec![u32::MAX; old_desc_types.len()];
    for (old_idx, ty) in old_desc_types.into_iter().enumerate() {
        if live_descs.contains(&ty) {
            let new_idx = desc_types.len() as u32;
            old_to_new[old_idx] = new_idx;
            desc_types.push(ty);
        }
    }

    DescMap { desc_types, old_to_new }
}

fn seed_ty_owners(
    ty: &Ty,
    a: &Analysis,
    classes: &mut HashSet<String>,
    shapes: &mut HashSet<u32>,
) {
    ty.any_part(&mut |part| {
        match part {
            Ty::Class(c) => {
                if a.classes.contains_key(c) {
                    classes.insert(c.clone());
                }
            }
            Ty::Shape(s) => {
                if (*s as usize) < a.shapes.len() {
                    shapes.insert(*s);
                }
            }
            Ty::Tuple(items) => {
                if let Some(&s) = a.tuple_shape.get(items.as_slice())
                    && (s as usize) < a.shapes.len()
                {
                    shapes.insert(s);
                }
            }
            Ty::Fn(sig) => {
                if let Some(tp) = &sig.this_param {
                    seed_ty_owners(tp, a, classes, shapes);
                }
            }
            _ => {}
        }
        false
    });
}

fn seed_place_owners(
    place: &Place,
    a: &Analysis,
    classes: &mut HashSet<String>,
    shapes: &mut HashSet<u32>,
) {
    if let Place::Field { owner, .. } = place {
        match owner {
            FieldOwner::Class(c) => {
                if a.classes.contains_key(c) {
                    classes.insert(c.clone());
                }
            }
            FieldOwner::Shape(s) | FieldOwner::Tuple(s) if (*s as usize) < a.shapes.len() => {
                shapes.insert(*s);
            }
            _ => {}
        }
    }
}

fn seed_rvalue_owners(
    rv: &RValue,
    a: &Analysis,
    classes: &mut HashSet<String>,
    shapes: &mut HashSet<u32>,
) {
    match rv {
        RValue::New { class, .. } | RValue::NativeNew { class } => {
            if a.classes.contains_key(class) {
                classes.insert(class.clone());
            }
        }
        RValue::Object { shape, .. } | RValue::Tuple { shape, .. } => {
            if (*shape as usize) < a.shapes.len() {
                shapes.insert(*shape);
            }
        }
        RValue::Load(place) => seed_place_owners(place, a, classes, shapes),
        RValue::IsInstance { base, class, .. } | RValue::IsExactClass { base, class, .. } => {
            if a.classes.contains_key(base) {
                classes.insert(base.clone());
            }
            if a.classes.contains_key(class) {
                classes.insert(class.clone());
            }
        }
        RValue::SumNew { desc: Some(t), .. }
        | RValue::SumGet { ty: t, .. }
        | RValue::Box(_, t)
        | RValue::Unbox(_, t)
        | RValue::FromBits(_, t)
        | RValue::Array { elem: t, .. } => seed_ty_owners(t, a, classes, shapes),
        RValue::DescIs { ask, .. } => match ask {
            DescAsk::Class(c) => {
                if a.classes.contains_key(c) {
                    classes.insert(c.clone());
                }
            }
            DescAsk::Exact(t) | DescAsk::Builtin(t) => seed_ty_owners(t, a, classes, shapes),
            DescAsk::ArrayBufferView | DescAsk::Word(_) => {}
        },
        RValue::NapiFrom(boxed) => seed_ty_owners(&boxed.1, a, classes, shapes),
        RValue::NapiInto(boxed) => seed_ty_owners(&boxed.1, a, classes, shapes),
        RValue::Call { func: Callee::Virtual { class, .. }, .. }
            if a.classes.contains_key(class) =>
        {
            classes.insert(class.clone());
        }
        _ => {}
    }
}

fn seed_band1_ty_shape(ty: &Ty, a: &Analysis, band1_shapes: &mut HashSet<u32>) {
    match ty.inner() {
        Ty::Shape(s) => {
            if (*s as usize) < a.shapes.len() {
                band1_shapes.insert(*s);
            }
        }
        Ty::Tuple(items) => {
            if let Some(&s) = a.tuple_shape.get(items.as_slice())
                && (s as usize) < a.shapes.len()
            {
                band1_shapes.insert(s);
            }
        }
        _ => {}
    }
}

fn build_layout_map(
    bodies: &[Body],
    a: &Analysis,
    witnesses: &BTreeMap<String, WitnessTable>,
    views: &BTreeMap<u32, Vec<ViewArm>>,
    envs: &[Vec<EnvSlot>],
    frames: &[Vec<FrameSlot>],
    live_classes: &HashSet<String>,
    live_shapes: &HashSet<u32>,
    desc_map: &DescMap,
) -> LayoutMap {
    let shape_count = a.shapes.len() as u32;
    let mut all_live_classes: HashSet<String> = HashSet::default();
    let mut all_live_shapes: HashSet<u32> = HashSet::default();
    let mut band1_shapes: HashSet<u32> = HashSet::default();

    for c in live_classes {
        if a.classes.contains_key(c) {
            all_live_classes.insert(c.clone());
        }
    }
    for &s in live_shapes {
        if s < shape_count {
            all_live_shapes.insert(s);
        }
    }

    for ty in &desc_map.desc_types {
        seed_ty_owners(ty, a, &mut all_live_classes, &mut all_live_shapes);
        seed_band1_ty_shape(ty, a, &mut band1_shapes);
    }

    for table in witnesses.values() {
        seed_ty_owners(&table.receiver, a, &mut all_live_classes, &mut all_live_shapes);
        seed_band1_ty_shape(&table.receiver, a, &mut band1_shapes);
    }

    for arms in views.values() {
        for arm in arms {
            if arm.is_view {
                continue;
            }
            if arm.id < shape_count {
                all_live_shapes.insert(arm.id);
                band1_shapes.insert(arm.id);
            } else {
                let ci = (arm.id - shape_count) as usize;
                if let Some(name) = a.union_classes.get(ci)
                    && a.classes.contains_key(name)
                {
                    all_live_classes.insert(name.clone());
                }
            }
        }
    }

    for slots in envs {
        for slot in slots {
            seed_ty_owners(&slot.ty, a, &mut all_live_classes, &mut all_live_shapes);
        }
    }
    for slots in frames {
        for slot in slots {
            seed_ty_owners(&slot.ty, a, &mut all_live_classes, &mut all_live_shapes);
        }
    }

    for body in bodies {
        seed_ty_owners(&body.ret.0, a, &mut all_live_classes, &mut all_live_shapes);
        for local in &body.locals {
            seed_ty_owners(&local.ty, a, &mut all_live_classes, &mut all_live_shapes);
        }
        for bid in body.rpo() {
            let blk = &body.blocks[bid as usize];
            for st in &blk.stmts {
                match &st.kind {
                    StmtKind::Assign(place, rv) => {
                        seed_place_owners(place, a, &mut all_live_classes, &mut all_live_shapes);
                        seed_rvalue_owners(rv, a, &mut all_live_classes, &mut all_live_shapes);
                    }
                    StmtKind::Eval(rv) => {
                        seed_rvalue_owners(rv, a, &mut all_live_classes, &mut all_live_shapes);
                    }
                    _ => {}
                }
            }
            match &blk.term {
                Term::Call { func, dest, .. } => {
                    if let Callee::Virtual { class, .. } = func
                        && a.classes.contains_key(class)
                    {
                        all_live_classes.insert(class.clone());
                    }
                    if let Some(place) = dest {
                        seed_place_owners(place, a, &mut all_live_classes, &mut all_live_shapes);
                    }
                }
                Term::Await { dest: Some(place), .. } => {
                    seed_place_owners(place, a, &mut all_live_classes, &mut all_live_shapes);
                }
                _ => {}
            }
        }
    }

    // Close `all_live_classes` upwards over `a.classes[c].base` so the live
    // class forest is connected and `class_subtree[base]` spans every live
    // descendant contiguously.
    let seed_classes: Vec<String> = all_live_classes.iter().cloned().collect();
    for start in seed_classes {
        let mut cur = a.classes.get(&start).and_then(|ci| ci.base.as_deref());
        let mut guard: HashSet<&str> = HashSet::default();
        guard.insert(start.as_str());
        while let Some(base) = cur {
            if !guard.insert(base) {
                break;
            }
            if a.classes.contains_key(base) {
                all_live_classes.insert(base.to_string());
                cur = a.classes.get(base).and_then(|ci| ci.base.as_deref());
            } else {
                break;
            }
        }
    }

    // Close `all_live_shapes` over `a.widened` (both directions) and
    // `a.layout_twins` so widened layouts and twin layouts share live IDs.
    let mut reverse_widened: HashMap<u32, Vec<u32>> = HashMap::default();
    for (&narrow, widers) in &a.widened {
        for &w in widers.iter() {
            reverse_widened.entry(w).or_default().push(narrow);
        }
    }
    let mut shape_work: Vec<u32> = all_live_shapes.iter().copied().collect();
    while let Some(s) = shape_work.pop() {
        if let Some(widers) = a.widened.get(&s) {
            for &w in widers.iter() {
                if w < shape_count && all_live_shapes.insert(w) {
                    shape_work.push(w);
                }
            }
        }
        if let Some(narrows) = reverse_widened.get(&s) {
            for &n in narrows {
                if n < shape_count && all_live_shapes.insert(n) {
                    shape_work.push(n);
                }
            }
        }
        if let Some(twins) = a.layout_twins.get(s as usize) {
            for &t in twins.iter() {
                if t < shape_count && all_live_shapes.insert(t) {
                    shape_work.push(t);
                }
            }
        }
    }

    // Expand `band1_shapes` with live transitive widened shapes and layout-twin
    // representatives so `tsi_layout_to_desc` only spans Band 1.
    let mut band1_work: Vec<u32> = band1_shapes.iter().copied().collect();
    while let Some(s) = band1_work.pop() {
        if let Some(widers) = a.widened.get(&s) {
            for &w in widers.iter() {
                if all_live_shapes.contains(&w) && band1_shapes.insert(w) {
                    band1_work.push(w);
                }
            }
        }
        if let Some(rep) = a.layout_twins.get(s as usize).and_then(|twins| twins.first().copied())
            && all_live_shapes.contains(&rep)
            && band1_shapes.insert(rep)
        {
            band1_work.push(rep);
        }
    }
    band1_shapes.retain(|s| all_live_shapes.contains(s));

    // Deterministic priority-banded ID assignment starting at 1 (0 reserved).
    let mut next: u32 = 1;

    // Band 1A: Live classes in deterministic DFS pre-order.
    let mut children: HashMap<&str, Vec<&str>> = HashMap::default();
    let mut roots: Vec<&str> = Vec::new();
    for name in &all_live_classes {
        let base = a.classes.get(name).and_then(|ci| ci.base.as_deref());
        match base {
            Some(b) if all_live_classes.contains(b) && b != name.as_str() => {
                children.entry(b).or_default().push(name.as_str());
            }
            _ => roots.push(name.as_str()),
        }
    }
    roots.sort_unstable();
    for kids in children.values_mut() {
        kids.sort_unstable();
    }
    let mut class_ids: HashMap<String, u32> = HashMap::default();
    let mut class_subtree: HashMap<String, (u32, u32)> = HashMap::default();
    fn dfs_classes(
        name: &str,
        children: &HashMap<&str, Vec<&str>>,
        next: &mut u32,
        class_ids: &mut HashMap<String, u32>,
        class_subtree: &mut HashMap<String, (u32, u32)>,
    ) {
        if class_ids.contains_key(name) {
            return;
        }
        let lo = *next;
        *next += 1;
        class_ids.insert(name.to_string(), lo);
        if let Some(kids) = children.get(name) {
            for &kid in kids {
                dfs_classes(kid, children, next, class_ids, class_subtree);
            }
        }
        let hi = *next - 1;
        class_subtree.insert(name.to_string(), (lo, hi));
    }
    for root in roots {
        dfs_classes(root, &children, &mut next, &mut class_ids, &mut class_subtree);
    }
    if class_ids.len() < all_live_classes.len() {
        let mut rest: Vec<&str> = all_live_classes
            .iter()
            .map(String::as_str)
            .filter(|k| !class_ids.contains_key(*k))
            .collect();
        rest.sort_unstable();
        for k in rest {
            dfs_classes(k, &children, &mut next, &mut class_ids, &mut class_subtree);
        }
    }

    // Band 1B: `band1_shapes` (desc / witness / view shapes), sorted.
    let mut shape_ids: HashMap<u32, u32> = HashMap::default();
    let mut band1_sorted: Vec<u32> = band1_shapes.iter().copied().collect();
    band1_sorted.sort_unstable();
    for s in band1_sorted {
        shape_ids.insert(s, next);
        next += 1;
    }

    // Band 1C: `closure_lid` (always 1 reserved slot at the end of Band 1).
    let closure_lid = Some(next);
    next += 1;

    // Band 2: All remaining live shapes, sorted.
    let mut band2_sorted: Vec<u32> =
        all_live_shapes.iter().copied().filter(|s| !band1_shapes.contains(s)).collect();
    band2_sorted.sort_unstable();
    for s in band2_sorted {
        shape_ids.insert(s, next);
        next += 1;
    }

    // Populate `old_to_new` indexed by old `Analysis::layout_id`.
    let mut old_to_new: Vec<u32> = vec![u32::MAX; a.layout_ids() as usize];
    for (c, &new_id) in &class_ids {
        if let Some(old_id) = a.layout_id(&FieldOwner::Class(c.clone()))
            && (old_id as usize) < old_to_new.len()
        {
            old_to_new[old_id as usize] = new_id;
        }
    }
    for (&s, &new_id) in &shape_ids {
        if let Some(old_id) = a.layout_id(&FieldOwner::Shape(s))
            && (old_id as usize) < old_to_new.len()
        {
            old_to_new[old_id as usize] = new_id;
        }
    }

    LayoutMap {
        old_to_new,
        class_ids,
        class_subtree,
        shape_ids,
        closure_lid,
        count: next.max(1),
    }
}

fn rewrite_views(views: &mut BTreeMap<u32, Vec<ViewArm>>, layout_map: &LayoutMap) {
    for arms in views.values_mut() {
        arms.retain_mut(|arm| {
            if arm.is_view {
                return true;
            }
            match layout_map.old_to_new.get(arm.id as usize).copied() {
                Some(new_id) if new_id != u32::MAX => {
                    arm.id = new_id;
                    true
                }
                _ => false,
            }
        });
        arms.sort_by(|a, b| (a.is_view, a.id, &a.table).cmp(&(b.is_view, b.id, &b.table)));
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LocalTag {
    Unassigned,
    UnionIdx,
    DescId,
    Other,
}

fn join_tag(a: LocalTag, b: LocalTag) -> LocalTag {
    match (a, b) {
        (LocalTag::Unassigned, x) | (x, LocalTag::Unassigned) => x,
        (x, y) if x == y => x,
        _ => LocalTag::Other,
    }
}

fn classify_locals(body: &Body) -> Vec<LocalTag> {
    let mut tags = vec![LocalTag::Unassigned; body.locals.len()];
    for &p in &body.params {
        if (p as usize) < tags.len() {
            tags[p as usize] = LocalTag::Other;
        }
    }
    for (idx, decl) in body.locals.iter().enumerate() {
        if decl.boxed || decl.cell {
            tags[idx] = LocalTag::Other;
        }
    }
    let mut copy_edges: Vec<(LocalId, LocalId)> = Vec::new();
    for blk in &body.blocks {
        for st in &blk.stmts {
            if let StmtKind::Assign(Place::Local(dst), rv) = &st.kind {
                let d = *dst as usize;
                match rv {
                    RValue::UnionIndex(_) => {
                        tags[d] = join_tag(tags[d], LocalTag::UnionIdx);
                    }
                    RValue::DescId(_) => {
                        tags[d] = join_tag(tags[d], LocalTag::DescId);
                    }
                    RValue::Use(
                        Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)),
                    )
                    | RValue::Load(Place::Local(src)) => {
                        copy_edges.push((*dst, *src));
                    }
                    _ => {
                        tags[d] = LocalTag::Other;
                    }
                }
            }
        }
        if let Term::Call { dest: Some(Place::Local(dst)), .. }
        | Term::Await { dest: Some(Place::Local(dst)), .. } = &blk.term
        {
            tags[*dst as usize] = LocalTag::Other;
        }
    }
    let mut changed = true;
    while changed {
        changed = false;
        for &(dst, src) in &copy_edges {
            let joined = join_tag(tags[dst as usize], tags[src as usize]);
            if joined != tags[dst as usize] {
                tags[dst as usize] = joined;
                changed = true;
            }
        }
    }
    tags
}

fn rewrite_binary_cmp(
    rv: &mut RValue,
    tags: &[LocalTag],
    layout_map: &LayoutMap,
    desc_map: &DescMap,
    desc_prefix_live: &[u32],
) {
    let RValue::Binary(op, left, right) = rv else { return };
    let local_tag = |opnd: &Operand| -> Option<LocalTag> {
        let l = match opnd.place() {
            Some(Place::Local(l)) => *l as usize,
            _ => return None,
        };
        match tags.get(l).copied() {
            Some(t @ (LocalTag::UnionIdx | LocalTag::DescId)) => Some(t),
            _ => None,
        }
    };
    let (tag, is_local_left, val) = match (local_tag(left), &*left, local_tag(right), &*right) {
        (Some(t), _, None, Operand::Const(Const::Int(v))) => (t, true, *v),
        (None, Operand::Const(Const::Int(v)), Some(t), _) => (t, false, *v),
        _ => return,
    };

    match *op {
        BinOp::Eq | BinOp::Ne => {
            if val < 0 {
                return;
            }
            let map = match tag {
                LocalTag::UnionIdx => &layout_map.old_to_new,
                LocalTag::DescId => &desc_map.old_to_new,
                _ => return,
            };
            match map.get(val as usize).copied() {
                Some(new_id) if new_id != u32::MAX => {
                    let target = if is_local_left { right } else { left };
                    *target = Operand::Const(Const::Int(i64::from(new_id)));
                }
                _ => {
                    *rv = RValue::Use(Operand::Const(Const::Bool(*op == BinOp::Ne)));
                }
            }
        }
        BinOp::Ge | BinOp::Gt | BinOp::Lt | BinOp::Le if tag == LocalTag::DescId && val >= 0 => {
            // `DescMap` strictly preserves the relative order of surviving
            // descriptor indices, so monotonic threshold checks against
            // `desc_len` / `total_desc_len` remap via `desc_prefix_live`.
            let eff_op = if is_local_left {
                *op
            } else {
                match *op {
                    BinOp::Ge => BinOp::Le,
                    BinOp::Le => BinOp::Ge,
                    BinOp::Gt => BinOp::Lt,
                    BinOp::Lt => BinOp::Gt,
                    other => other,
                }
            };
            let local_opnd = if is_local_left { left.clone() } else { right.clone() };
            let prefix_live = |k: i64| -> i64 {
                let idx = (k as usize).min(desc_map.old_to_new.len());
                i64::from(desc_prefix_live[idx])
            };
            let (new_op, new_k) = match eff_op {
                BinOp::Ge => (BinOp::Ge, prefix_live(val)),
                BinOp::Lt => (BinOp::Lt, prefix_live(val)),
                BinOp::Gt => (BinOp::Ge, prefix_live(val.saturating_add(1))),
                BinOp::Le => (BinOp::Lt, prefix_live(val.saturating_add(1))),
                _ => return,
            };
            *rv = RValue::Binary(new_op, local_opnd, Operand::Const(Const::Int(new_k)));
        }
        _ => {}
    }
}

fn rewrite_bodies(bodies: &mut [Body], layout_map: &LayoutMap, desc_map: &DescMap) {
    let mut desc_prefix_live: Vec<u32> = Vec::with_capacity(desc_map.old_to_new.len() + 1);
    desc_prefix_live.push(0);
    let mut acc = 0u32;
    for &mapped in &desc_map.old_to_new {
        if mapped != u32::MAX {
            acc += 1;
        }
        desc_prefix_live.push(acc);
    }

    for body in bodies.iter_mut() {
        let tags = classify_locals(body);
        if !tags.iter().any(|t| matches!(t, LocalTag::UnionIdx | LocalTag::DescId)) {
            continue;
        }
        let mut dropped_arm = false;
        for blk in &mut body.blocks {
            for st in &mut blk.stmts {
                match &mut st.kind {
                    StmtKind::Assign(_, rv) | StmtKind::Eval(rv) => {
                        rewrite_binary_cmp(rv, &tags, layout_map, desc_map, &desc_prefix_live);
                    }
                    _ => {}
                }
            }
            if let Term::Switch { scrutinee, arms, default } = &mut blk.term
                && let Some(Place::Local(l)) = scrutinee.place()
            {
                let map = match tags.get(*l as usize).copied() {
                    Some(LocalTag::UnionIdx) => &layout_map.old_to_new,
                    Some(LocalTag::DescId) => &desc_map.old_to_new,
                    _ => continue,
                };
                let before = arms.len();
                let mut seen_new: HashSet<i64> = HashSet::default();
                arms.retain_mut(|(c, _)| {
                    let Const::Int(v) = *c else {
                        return true;
                    };
                    if v < 0 {
                        return seen_new.insert(v);
                    }
                    match map.get(v as usize).copied() {
                        Some(new_id) if new_id != u32::MAX => {
                            let nv = i64::from(new_id);
                            *c = Const::Int(nv);
                            seen_new.insert(nv)
                        }
                        _ => false,
                    }
                });
                if arms.len() != before {
                    dropped_arm = true;
                }
                if arms.is_empty() {
                    let def = *default;
                    blk.term = Term::Goto(def);
                }
            }
        }
        if dropped_arm {
            crate::mir::clear_unreachable(body);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infer::{ClassInfo, Field, Shape};
    use crate::mir::Stmt;
    use crate::ty::Repr;
    use oxc_span::Span;

    fn make_class(name: &str, base: Option<&str>) -> ClassInfo {
        ClassInfo {
            presence_words: 0,
            open: false,
            index_value: None,
            name: name.to_string(),
            base: base.map(str::to_string),
            fields: vec![Field {
                optional: false,
                name: "x".into(),
                ty: Ty::Num,
                repr: Repr::F64,
            }],
            field_origins: HashMap::default(),
            methods: HashMap::default(),
            vslots: Vec::new(),
            abstract_members: Vec::new(),
            is_abstract: false,
            polymorphic: false,
            getters: HashMap::default(),
            setters: HashMap::default(),
            statics: Vec::new(),
            proto: Vec::new(),
            instance_proto: None,
            hidden: HashSet::default(),
            static_methods: HashMap::default(),
            static_getters: HashMap::default(),
            static_setters: HashMap::default(),
            ctor: None,
            constructor_surface: None,
            ctor_repr: Vec::new(),
            ctor_min: 0,
            ctor_rest: false,
            ctor_length: 0,
            has_ctor: false,
            size: 8,
            native: None,
        }
    }

    fn make_shape(name: &str) -> Shape {
        Shape {
            name: Some(name.to_string()),
            fields: vec![Field {
                optional: false,
                name: "v".into(),
                ty: Ty::Num,
                repr: Repr::F64,
            }],
            size: 8,
            ..Shape::default()
        }
    }

    #[test]
    fn layout_map_dfs_ranges_and_band1_priority() {
        let mut a = Analysis::default();
        // Shapes: 0 = dead, 1 = band2 live, 2 = band1 desc, 3 = band1 widened from 2
        a.shapes.push(make_shape("DeadShape"));
        a.shapes.push(make_shape("Band2Shape"));
        a.shapes.push(make_shape("DescShape"));
        a.shapes.push(make_shape("WidenedDescShape"));
        a.widened.insert(2, std::sync::Arc::from([3u32]));

        // Classes: Animal -> {Cat, Dog}, Vehicle, DeadClass
        for (name, base) in [
            ("Animal", None),
            ("Dog", Some("Animal")),
            ("Cat", Some("Animal")),
            ("Vehicle", None),
            ("DeadClass", None),
        ] {
            a.classes.insert(name.into(), make_class(name, base));
            a.class_order.push(name.into());
        }
        a.number_union_classes();
        a.described.push(Ty::Shape(2));

        // Verify `LayoutMap::identity` matches `Analysis` exactly.
        let id_map = LayoutMap::identity(&a);
        assert_eq!(id_map.layout_ids(), a.layout_ids());
        assert_eq!(id_map.closure_lid, None);
        for c in ["Animal", "Cat", "Dog", "Vehicle", "DeadClass"] {
            assert_eq!(
                id_map.layout_id(&FieldOwner::Class(c.into())),
                a.layout_id(&FieldOwner::Class(c.into()))
            );
            assert_eq!(id_map.class_id_range(c), a.class_id_range(c));
        }
        for s in 0..4 {
            assert_eq!(id_map.layout_id(&FieldOwner::Shape(s)), a.layout_id(&FieldOwner::Shape(s)));
        }

        // Compact: Cat + Dog (closes upwards to Animal) + Vehicle are live; DeadClass is dead.
        // Shapes 1 (band2), 2 (band1 desc), 3 (widened from 2 -> band1) are live; shape 0 is dead.
        let mut bodies = Vec::new();
        let witnesses = BTreeMap::new();
        let mut views = BTreeMap::new();
        let mut live_classes = HashSet::default();
        live_classes.insert("Dog".into());
        live_classes.insert("Cat".into());
        live_classes.insert("Vehicle".into());
        let mut live_shapes = HashSet::default();
        live_shapes.insert(1);
        live_shapes.insert(2);
        let mut live_descs = HashSet::default();
        live_descs.insert(Ty::Shape(2));

        let (lmap, dmap) = compact_post_dce(
            &mut bodies,
            &a,
            &witnesses,
            &mut views,
            &[],
            &[],
            &live_classes,
            &live_shapes,
            &mut live_descs,
            &[],
        );

        assert_eq!(dmap.desc_types.as_slice(), &[Ty::Shape(2)]);
        // Dead class and dead shape have no compact ID.
        assert_eq!(lmap.layout_id(&FieldOwner::Class("DeadClass".into())), None);
        assert_eq!(lmap.layout_id(&FieldOwner::Shape(0)), None);
        let old_dead_cls = a.layout_id(&FieldOwner::Class("DeadClass".into())).unwrap();
        assert_eq!(lmap.old_to_new[old_dead_cls as usize], u32::MAX);
        assert_eq!(lmap.old_to_new[0], u32::MAX);

        // Band 1A: Animal -> Cat, Dog contiguous; Vehicle separate.
        let animal_id = lmap.layout_id(&FieldOwner::Class("Animal".into())).unwrap();
        let cat_id = lmap.layout_id(&FieldOwner::Class("Cat".into())).unwrap();
        let dog_id = lmap.layout_id(&FieldOwner::Class("Dog".into())).unwrap();
        let veh_id = lmap.layout_id(&FieldOwner::Class("Vehicle".into())).unwrap();
        let (a_lo, a_hi) = lmap.class_id_range("Animal").unwrap();
        assert_eq!(a_lo, 1);
        assert_eq!(a_lo, animal_id);
        assert_eq!(a_hi - a_lo + 1, 3);
        assert!((a_lo..=a_hi).contains(&cat_id));
        assert!((a_lo..=a_hi).contains(&dog_id));
        assert!(veh_id > a_hi);

        // Band 1B < Band 1C (closure_lid) < Band 2 < count.
        let s2 = lmap.layout_id(&FieldOwner::Shape(2)).unwrap();
        let s3 = lmap.layout_id(&FieldOwner::Shape(3)).unwrap();
        let clid = lmap.layout_id(&FieldOwner::Closure).unwrap();
        let s1 = lmap.layout_id(&FieldOwner::Shape(1)).unwrap();
        assert!(veh_id < s2 && s2 < s3);
        assert!(s3 < clid);
        assert!(clid < s1);
        assert_eq!(lmap.layout_ids(), s1 + 1);
    }

    #[test]
    fn union_index_switch_eq_and_views_remapping_drops_dead_arms() {
        let span = Span::default();
        let mut a = Analysis::default();
        a.shapes.push(make_shape("Dead0"));
        a.shapes.push(make_shape("Live1"));
        a.shapes.push(make_shape("Dead2"));
        a.shapes.push(make_shape("Live3"));
        a.classes.insert("LiveCls".into(), make_class("LiveCls", None));
        a.classes.insert("DeadCls".into(), make_class("DeadCls", None));
        a.class_order.push("LiveCls".into());
        a.class_order.push("DeadCls".into());
        a.number_union_classes();

        let old_live_cls = a.layout_id(&FieldOwner::Class("LiveCls".into())).unwrap();
        let old_dead_cls = a.layout_id(&FieldOwner::Class("DeadCls".into())).unwrap();

        let mut body = Body::new("test_union".into(), (Ty::Num, Repr::Int));
        let arg = body.new_local(Ty::Unknown, Repr::F64, None);
        let idx = body.new_local(Ty::Num, Repr::Int, None);
        let idx_copy = body.new_local(Ty::Num, Repr::Int, None);
        let eq_dead = body.new_local(Ty::Bool, Repr::Int, None);
        let ne_dead = body.new_local(Ty::Bool, Repr::Int, None);
        let eq_live = body.new_local(Ty::Bool, Repr::Int, None);
        body.params.push(arg);

        let b_entry = body.new_block();
        let b_live1 = body.new_block();
        let b_dead2 = body.new_block();
        let b_live_cls = body.new_block();
        let b_dead_cls = body.new_block();
        let b_def = body.new_block();

        body.blocks[b_entry as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(Place::Local(idx), RValue::UnionIndex(Operand::Copy(Place::Local(arg)))),
                span,
            ),
            Stmt::new(
                StmtKind::Assign(Place::Local(idx_copy), RValue::Use(Operand::Copy(Place::Local(idx)))),
                span,
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(eq_dead),
                    RValue::Binary(BinOp::Eq, Operand::Copy(Place::Local(idx_copy)), Operand::Const(Const::Int(2))),
                ),
                span,
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(ne_dead),
                    RValue::Binary(BinOp::Ne, Operand::Const(Const::Int(i64::from(old_dead_cls))), Operand::Copy(Place::Local(idx))),
                ),
                span,
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(eq_live),
                    RValue::Binary(BinOp::Eq, Operand::Copy(Place::Local(idx)), Operand::Const(Const::Int(3))),
                ),
                span,
            ),
        ]);
        body.blocks[b_entry as usize].term = Term::Switch {
            scrutinee: Operand::Copy(Place::Local(idx_copy)),
            arms: vec![
                (Const::Int(1), b_live1),
                (Const::Int(2), b_dead2),
                (Const::Int(i64::from(old_live_cls)), b_live_cls),
                (Const::Int(i64::from(old_dead_cls)), b_dead_cls),
            ],
            default: b_def,
        };
        body.blocks[b_live1 as usize].term = Term::Return(Some(Operand::Const(Const::Int(10))));
        body.blocks[b_dead2 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(Place::Local(eq_dead), RValue::Use(Operand::Const(Const::Bool(true)))),
            span,
        ));
        body.blocks[b_dead2 as usize].term = Term::Return(Some(Operand::Const(Const::Int(20))));
        body.blocks[b_live_cls as usize].term = Term::Return(Some(Operand::Const(Const::Int(30))));
        body.blocks[b_dead_cls as usize].stmts.push(Stmt::new(
            StmtKind::Assign(Place::Local(eq_dead), RValue::Use(Operand::Const(Const::Bool(false)))),
            span,
        ));
        body.blocks[b_dead_cls as usize].term = Term::Return(Some(Operand::Const(Const::Int(40))));
        body.blocks[b_def as usize].term = Term::Return(Some(Operand::Const(Const::Int(0))));

        let mut bodies = vec![body];
        let witnesses = BTreeMap::new();
        let mut views = BTreeMap::new();
        views.insert(
            0,
            vec![
                ViewArm { is_view: false, id: 1, table: "vt.0.s1".into() },
                ViewArm { is_view: false, id: old_live_cls, table: "vt.0.cls".into() },
                ViewArm { is_view: true, id: 99, table: "vt.0.nested".into() },
            ],
        );
        let mut live_classes = HashSet::default();
        live_classes.insert("LiveCls".into());
        let mut live_shapes = HashSet::default();
        live_shapes.insert(1);
        live_shapes.insert(3);
        let mut live_descs = HashSet::default();

        let (lmap, _) = compact_post_dce(
            &mut bodies,
            &a,
            &witnesses,
            &mut views,
            &[],
            &[],
            &live_classes,
            &live_shapes,
            &mut live_descs,
            &[],
        );

        let b = &bodies[0];
        assert!(crate::verify::verify(b).is_ok());

        let new_s1 = i64::from(lmap.layout_id(&FieldOwner::Shape(1)).unwrap());
        let new_s3 = i64::from(lmap.layout_id(&FieldOwner::Shape(3)).unwrap());
        let new_cls = i64::from(lmap.layout_id(&FieldOwner::Class("LiveCls".into())).unwrap());

        // Dead comparisons folded; live comparison remapped.
        assert!(matches!(
            &b.blocks[b_entry as usize].stmts[2].kind,
            StmtKind::Assign(_, RValue::Use(Operand::Const(Const::Bool(false))))
        ));
        assert!(matches!(
            &b.blocks[b_entry as usize].stmts[3].kind,
            StmtKind::Assign(_, RValue::Use(Operand::Const(Const::Bool(true))))
        ));
        assert!(matches!(
            &b.blocks[b_entry as usize].stmts[4].kind,
            StmtKind::Assign(_, RValue::Binary(BinOp::Eq, _, Operand::Const(Const::Int(v)))) if *v == new_s3
        ));

        // Switch only keeps live arms with remapped compact IDs.
        let Term::Switch { arms, .. } = &b.blocks[b_entry as usize].term else {
            panic!("expected switch");
        };
        assert_eq!(
            arms.as_slice(),
            &[(Const::Int(new_s1), b_live1), (Const::Int(new_cls), b_live_cls)]
        );

        // Dead blocks were cleared.
        assert!(b.blocks[b_dead2 as usize].stmts.is_empty());
        assert!(matches!(b.blocks[b_dead2 as usize].term, Term::Unreachable));
        assert!(b.blocks[b_dead_cls as usize].stmts.is_empty());
        assert!(matches!(b.blocks[b_dead_cls as usize].term, Term::Unreachable));

        // ViewArms remapped in-place while `is_view: true` stayed untouched.
        let v0 = &views[&0];
        assert!(v0.iter().any(|arm| !arm.is_view && arm.id == new_s1 as u32 && arm.table == "vt.0.s1"));
        assert!(v0.iter().any(|arm| !arm.is_view && arm.id == new_cls as u32 && arm.table == "vt.0.cls"));
        assert!(v0.iter().any(|arm| arm.is_view && arm.id == 99 && arm.table == "vt.0.nested"));
    }

    #[test]
    fn desc_map_compaction_switch_and_threshold_remapping() {
        let span = Span::default();
        let mut a = Analysis::default();
        for i in 0..5 {
            a.shapes.push(make_shape(&format!("S{i}")));
        }
        // Old described order: [S0(dead), S1(live), S2(dead), S3(live)] + fresh [S4(live)]
        a.described = vec![Ty::Shape(0), Ty::Shape(1), Ty::Shape(2), Ty::Shape(3)];
        let builder_fresh = vec![Ty::Shape(4)];

        let mut body = Body::new("test_desc".into(), (Ty::Num, Repr::Int));
        let arg = body.new_local(Ty::Unknown, Repr::F64, None);
        let did = body.new_local(Ty::Num, Repr::Int, None);
        let is_fresh = body.new_local(Ty::Bool, Repr::Int, None);
        let eq_dead = body.new_local(Ty::Bool, Repr::Int, None);
        let eq_live = body.new_local(Ty::Bool, Repr::Int, None);
        body.params.push(arg);

        let b_entry = body.new_block();
        let b_s0 = body.new_block();
        let b_s1 = body.new_block();
        let b_s2 = body.new_block();
        let b_s3 = body.new_block();
        let b_def = body.new_block();
        let b_fresh = body.new_block();
        let b_miss = body.new_block();

        body.blocks[b_entry as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(Place::Local(did), RValue::DescId(Operand::Copy(Place::Local(arg)))),
                span,
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(eq_dead),
                    RValue::Binary(BinOp::Eq, Operand::Copy(Place::Local(did)), Operand::Const(Const::Int(2))),
                ),
                span,
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(eq_live),
                    RValue::Binary(BinOp::Eq, Operand::Copy(Place::Local(did)), Operand::Const(Const::Int(3))),
                ),
                span,
            ),
        ]);
        body.blocks[b_entry as usize].term = Term::Switch {
            scrutinee: Operand::Copy(Place::Local(did)),
            arms: vec![
                (Const::Int(0), b_s0),
                (Const::Int(1), b_s1),
                (Const::Int(2), b_s2),
                (Const::Int(3), b_s3),
            ],
            default: b_def,
        };
        body.blocks[b_s0 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(Place::Local(eq_dead), RValue::Use(Operand::Const(Const::Bool(true)))),
            span,
        ));
        body.blocks[b_s0 as usize].term = Term::Return(Some(Operand::Const(Const::Int(0))));
        body.blocks[b_s1 as usize].term = Term::Return(Some(Operand::Const(Const::Int(1))));
        body.blocks[b_s2 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(Place::Local(eq_dead), RValue::Use(Operand::Const(Const::Bool(true)))),
            span,
        ));
        body.blocks[b_s2 as usize].term = Term::Return(Some(Operand::Const(Const::Int(2))));
        body.blocks[b_s3 as usize].term = Term::Return(Some(Operand::Const(Const::Int(3))));
        body.blocks[b_def as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(is_fresh),
                RValue::Binary(BinOp::Ge, Operand::Copy(Place::Local(did)), Operand::Const(Const::Int(4))),
            ),
            span,
        ));
        body.blocks[b_def as usize].term = Term::If {
            cond: Operand::Copy(Place::Local(is_fresh)),
            then: b_fresh,
            else_: b_miss,
        };
        body.blocks[b_fresh as usize].term = Term::Return(Some(Operand::Const(Const::Int(4))));
        body.blocks[b_miss as usize].term = Term::Return(Some(Operand::Const(Const::Int(-1))));

        let mut bodies = vec![body];
        let witnesses = BTreeMap::new();
        let mut views = BTreeMap::new();
        let live_classes = HashSet::default();
        let mut live_shapes = HashSet::default();
        live_shapes.insert(1);
        live_shapes.insert(3);
        live_shapes.insert(4);
        let mut live_descs = HashSet::default();
        live_descs.insert(Ty::Shape(1));
        live_descs.insert(Ty::Shape(3));
        live_descs.insert(Ty::Shape(4));

        let (_, dmap) = compact_post_dce(
            &mut bodies,
            &a,
            &witnesses,
            &mut views,
            &[],
            &[],
            &live_classes,
            &live_shapes,
            &mut live_descs,
            &builder_fresh,
        );

        assert_eq!(dmap.desc_types.as_slice(), &[Ty::Shape(1), Ty::Shape(3), Ty::Shape(4)]);
        assert_eq!(dmap.old_to_new.as_slice(), &[u32::MAX, 0, u32::MAX, 1, 2]);

        let b = &bodies[0];
        assert!(crate::verify::verify(b).is_ok());

        // Dead `Eq(2)` folded to `false`, live `Eq(3)` remapped to `1`.
        assert!(matches!(
            &b.blocks[b_entry as usize].stmts[1].kind,
            StmtKind::Assign(_, RValue::Use(Operand::Const(Const::Bool(false))))
        ));
        assert!(matches!(
            &b.blocks[b_entry as usize].stmts[2].kind,
            StmtKind::Assign(_, RValue::Binary(BinOp::Eq, _, Operand::Const(Const::Int(1))))
        ));

        // Switch keeps only live arms remapped to `0` and `1`.
        let Term::Switch { arms, .. } = &b.blocks[b_entry as usize].term else {
            panic!("expected switch");
        };
        assert_eq!(arms.as_slice(), &[(Const::Int(0), b_s1), (Const::Int(1), b_s3)]);

        // Fresh-desc threshold `did >= 4` remapped to `did >= 2` (2 live entries before index 4).
        assert!(matches!(
            &b.blocks[b_def as usize].stmts[0].kind,
            StmtKind::Assign(_, RValue::Binary(BinOp::Ge, _, Operand::Const(Const::Int(2))))
        ));

        // Dead arms' blocks cleared.
        assert!(b.blocks[b_s0 as usize].stmts.is_empty());
        assert!(matches!(b.blocks[b_s0 as usize].term, Term::Unreachable));
        assert!(b.blocks[b_s2 as usize].stmts.is_empty());
        assert!(matches!(b.blocks[b_s2 as usize].term, Term::Unreachable));
    }

    #[test]
    fn cycles_analyse_uses_compacted_layout_map() {
        let span = Span::default();
        let mut a = Analysis::default();
        // Add several dead shapes so uncompacted `layout_ids()` is much larger than compacted.
        for i in 0..20 {
            a.shapes.push(make_shape(&format!("Dead{i}")));
        }
        let mut ci = make_class("Node", None);
        ci.fields = vec![Field {
            optional: false,
            name: "next".into(),
            ty: Ty::Opt(std::sync::Arc::new(Ty::Class("Node".into())), crate::ty::Nullish::NULL),
            repr: Repr::F64,
        }];
        a.classes.insert("Node".into(), ci);
        a.class_order.push("Node".into());
        a.number_union_classes();

        let mut main = Body::new("main".into(), (Ty::Void, Repr::Int));
        main.is_entry = true;
        let n = main.new_local(Ty::Class("Node".into()), Repr::F64, None);
        let b0 = main.new_block();
        main.blocks[b0 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(n),
                    RValue::New { class: "Node".into(), args: Vec::new(), on_stack: false, ctor: false },
                ),
                span,
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Field { base: n, index: 0, owner: FieldOwner::Class("Node".into()) },
                    RValue::Use(Operand::Copy(Place::Local(n))),
                ),
                span,
            ),
        ]);
        main.blocks[b0 as usize].term = Term::Return(None);

        let mut bodies = vec![main];
        let witnesses = BTreeMap::new();
        let mut views = BTreeMap::new();
        let mut live_classes = HashSet::default();
        live_classes.insert("Node".into());
        let live_shapes = HashSet::default();
        let mut live_descs = HashSet::default();

        let (lmap, dmap) = compact_post_dce(
            &mut bodies,
            &a,
            &witnesses,
            &mut views,
            &[],
            &[],
            &live_classes,
            &live_shapes,
            &mut live_descs,
            &[],
        );
        let node_lid = lmap.layout_id(&FieldOwner::Class("Node".into())).unwrap();
        assert_eq!(node_lid, 1);
        assert!(lmap.layout_ids() < a.layout_ids());

        let cyclic = crate::own::cycles::analyse(
            &a,
            &bodies,
            &[],
            &dmap.desc_types,
            &witnesses,
            false,
            Some(&lmap),
        );
        assert_eq!(cyclic.of(&FieldOwner::Class("Node".into())), Some(node_lid));
        assert!(cyclic.table.len() >= lmap.layout_ids() as usize);
        assert!(cyclic.table.len() < a.layout_ids() as usize);
    }
}
