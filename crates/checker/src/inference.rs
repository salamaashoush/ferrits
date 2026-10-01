//! `inference.go`: type argument inference. An inference context holds one
//! `InferenceInfo` per type parameter; `inferTypes` walks a source type
//! against a target type in step and files every source that reaches a type
//! parameter as a covariant or contravariant candidate at the walk's
//! priority; `getInferredType` turns the candidates into one type, widened
//! and checked against the constraint the way `tsc` does it.

use rustc_hash::FxHashMap;

use crate::checker::{Checker, UnionReduction};
use crate::mapper::Mapper;
use crate::relater::VarianceFlags;
use crate::symbol::SymbolFlags;
use crate::types::*;

/// `InferencePriority`. Lower is stronger.
pub(crate) type Priority = i32;
pub(crate) const P_NAKED_TYPE_VARIABLE: Priority = 1 << 0;
pub(crate) const P_RETURN_TYPE: Priority = 1 << 7;
pub(crate) const P_NO_CONSTRAINTS: Priority = 1 << 9;
pub(crate) const P_ALWAYS_STRICT: Priority = 1 << 10;
const P_MAX: Priority = 1 << 11;
const P_CIRCULARITY: Priority = -1;
const P_IMPLIES_COMBINATION: Priority = P_RETURN_TYPE | (1 << 5) | (1 << 8);

#[derive(Clone, Debug)]
pub(crate) struct InferenceInfo {
    pub type_parameter: TypeId,
    pub candidates: Vec<TypeId>,
    pub contra_candidates: Vec<TypeId>,
    pub inferred: Option<TypeId>,
    pub priority: Priority,
    pub top_level: bool,
    pub is_fixed: bool,
}

impl InferenceInfo {
    pub fn new(tp: TypeId) -> Self {
        InferenceInfo {
            type_parameter: tp,
            candidates: Vec::new(),
            contra_candidates: Vec::new(),
            inferred: None,
            priority: P_MAX,
            top_level: true,
            is_fixed: false,
        }
    }
}

/// `InferenceContext`, without the mappers: those are built on demand
/// from the inferences.
#[derive(Clone, Debug)]
pub(crate) struct InferenceContext {
    pub inferences: Vec<InferenceInfo>,
    pub signature: Option<SignatureId>,
    /// The mapper of the instantiation the inference happens under, which
    /// a constraint is also read through (`nonFixingMapper` combined with
    /// it).
    pub outer_mapper: Option<crate::mapper::MapperId>,
}

/// One `inferTypes` walk's state.
struct State {
    original_target: TypeId,
    priority: Priority,
    inference_priority: Priority,
    contravariant: bool,
    bivariant: bool,
    visited: FxHashMap<(TypeId, TypeId), Priority>,
    source_stack: Vec<TypeId>,
    target_stack: Vec<TypeId>,
    expanding: u8,
}

impl Checker<'_> {
    pub(crate) fn new_inference_context(&self, params: &[TypeId], signature: Option<SignatureId>) -> InferenceContext {
        InferenceContext { inferences: params.iter().map(|p| InferenceInfo::new(*p)).collect(), signature, outer_mapper: None }
    }

    /// `InferenceContext.mapper`: each type parameter to its inferred type.
    pub(crate) fn inference_mapper(&mut self, ctx: &mut InferenceContext) -> crate::mapper::MapperId {
        let sources: Vec<TypeId> = ctx.inferences.iter().map(|i| i.type_parameter).collect();
        let targets = self.get_inferred_types(ctx);
        self.mapper(crate::mapper::Mapper::Array { sources, targets })
    }

    /// `inferTypes`.
    pub(crate) fn infer_types(&mut self, ctx: &mut InferenceContext, source: TypeId, target: TypeId, priority: Priority, contravariant: bool) {
        let mut n = State {
            original_target: target,
            priority,
            inference_priority: P_MAX,
            contravariant,
            bivariant: false,
            visited: FxHashMap::default(),
            source_stack: Vec::new(),
            target_stack: Vec::new(),
            expanding: 0,
        };
        self.infer_from(&mut n, ctx, source, target);
    }

    fn inference_index(ctx: &InferenceContext, t: TypeId) -> Option<usize> {
        ctx.inferences.iter().position(|i| i.type_parameter == t)
    }

    /// `inferFromTypes`.
    fn infer_from(&mut self, n: &mut State, ctx: &mut InferenceContext, source: TypeId, target: TypeId) {
        if !self.could_contain_type_variables(target, &mut FxHashMap::default()) {
            return;
        }
        // Two instantiations of one alias infer from their arguments.
        if let (Some(sa), Some(ta)) = (self.ty(source).alias.clone(), self.ty(target).alias.clone())
            && sa.symbol == ta.symbol
        {
            for (s, t) in sa.args.iter().zip(&ta.args) {
                self.infer_from(n, ctx, *s, *t);
            }
            return;
        }
        let mut source = source;
        let mut target = target;
        if source == target && self.flags(source).intersects(TypeFlags::UNION_OR_INTERSECTION) {
            for t in self.ty(source).types().to_vec() {
                self.infer_from(n, ctx, t, t);
            }
            return;
        }
        let tf = self.flags(target);
        if tf.intersects(TypeFlags::UNION) {
            // Members matched to identical members first; what is left of the
            // source infers to what is left of the target.
            let sources = if self.flags(source).intersects(TypeFlags::UNION) { self.ty(source).types().to_vec() } else { vec![source] };
            let targets = self.ty(target).types().to_vec();
            let (sources, targets) = self.infer_from_matching_types(n, ctx, sources, targets);
            if targets.is_empty() {
                return;
            }
            target = self.get_union_type(&targets);
            if sources.is_empty() {
                self.infer_with_priority(n, ctx, source, target, P_NAKED_TYPE_VARIABLE);
                return;
            }
            source = self.get_union_type(&sources);
        }
        let tf = self.flags(target);
        if tf.intersects(TypeFlags::TYPE_VARIABLE)
            && let Some(i) = Self::inference_index(ctx, target)
        {
            if self.object_flags(source).intersects(ObjectFlags::NON_INFERRABLE_TYPE) {
                return;
            }
            let info = &mut ctx.inferences[i];
            if !info.is_fixed {
                if n.priority < info.priority {
                    info.candidates.clear();
                    info.contra_candidates.clear();
                    info.top_level = true;
                    info.priority = n.priority;
                }
                if n.priority == info.priority {
                    if n.contravariant && !n.bivariant {
                        if !info.contra_candidates.contains(&source) {
                            info.contra_candidates.push(source);
                            info.inferred = None;
                        }
                    } else if !info.candidates.contains(&source) {
                        info.candidates.push(source);
                        info.inferred = None;
                    }
                }
                if n.priority & P_RETURN_TYPE == 0
                    && tf.intersects(TypeFlags::TYPE_PARAMETER)
                    && info.top_level
                    && !self.is_type_parameter_at_top_level(n.original_target, target)
                {
                    ctx.inferences[i].top_level = false;
                    ctx.inferences[i].inferred = None;
                }
            }
            n.inference_priority = n.inference_priority.min(n.priority);
            return;
        }
        let (sd, td) = (self.ty(source).data.clone(), self.ty(target).data.clone());
        match (&sd, &td) {
            (TypeData::Object(ObjectKind::Reference { target: st, args: sa }), TypeData::Object(ObjectKind::Reference { target: tt, args: ta }))
                if st == tt || (self.array_element_type(source).is_some() && self.array_element_type(target).is_some()) =>
            {
                let variances = if st == tt { self.get_variances(*st) } else { vec![VarianceFlags::COVARIANT] };
                self.infer_from_type_arguments(n, ctx, sa, ta, &variances);
            }
            (TypeData::Index { target: s }, TypeData::Index { target: t }) => {
                self.infer_from_contravariant(n, ctx, *s, *t);
            }
            (TypeData::IndexedAccess { object: so, index: si }, TypeData::IndexedAccess { object: to, index: ti }) => {
                self.infer_from(n, ctx, *so, *to);
                self.infer_from(n, ctx, *si, *ti);
            }
            _ if tf.intersects(TypeFlags::UNION_OR_INTERSECTION) => {
                let targets = self.ty(target).types().to_vec();
                self.infer_to_multiple_types(n, ctx, source, &targets, tf);
            }
            _ if self.flags(source).intersects(TypeFlags::UNION) => {
                for s in self.ty(source).types().to_vec() {
                    self.infer_from(n, ctx, s, target);
                }
            }
            _ => {
                let mut source = source;
                if !(n.priority & P_NO_CONSTRAINTS != 0 && self.flags(source).intersects(TypeFlags::INTERSECTION | TypeFlags::INSTANTIABLE)) {
                    let apparent = self.apparent_type(source);
                    if apparent != source && !self.flags(apparent).intersects(TypeFlags::OBJECT | TypeFlags::INTERSECTION) {
                        self.infer_from(n, ctx, apparent, target);
                        return;
                    }
                    source = apparent;
                }
                if self.flags(source).intersects(TypeFlags::OBJECT | TypeFlags::INTERSECTION) {
                    self.invoke_once(n, ctx, source, target);
                }
            }
        }
    }

    fn infer_from_matching_types(
        &mut self,
        n: &mut State,
        ctx: &mut InferenceContext,
        sources: Vec<TypeId>,
        targets: Vec<TypeId>,
    ) -> (Vec<TypeId>, Vec<TypeId>) {
        let mut matched_sources = Vec::new();
        let mut matched_targets = Vec::new();
        for &t in &targets {
            for &s in &sources {
                if self.is_type_or_base_identical(s, t) {
                    self.infer_from(n, ctx, s, t);
                    if !matched_sources.contains(&s) {
                        matched_sources.push(s);
                    }
                    if !matched_targets.contains(&t) {
                        matched_targets.push(t);
                    }
                }
            }
        }
        // `isTypeCloselyMatchedBy`: two references to one target, or two
        // types aliased by one alias.
        for &t in &targets {
            if matched_targets.contains(&t) {
                continue;
            }
            for &s in &sources {
                if matched_sources.contains(&s) {
                    continue;
                }
                if self.is_type_closely_matched_by(s, t) {
                    self.infer_from(n, ctx, s, t);
                    matched_sources.push(s);
                    if !matched_targets.contains(&t) {
                        matched_targets.push(t);
                    }
                }
            }
        }
        let sources = sources.into_iter().filter(|s| !matched_sources.contains(s)).collect();
        let targets = targets.into_iter().filter(|t| !matched_targets.contains(t)).collect();
        (sources, targets)
    }

    fn is_type_or_base_identical(&mut self, s: TypeId, t: TypeId) -> bool {
        if s == t {
            return true;
        }
        let rs = self.get_regular_type(s);
        if rs == t {
            return true;
        }
        // A literal is matched by its base primitive.
        let sf = self.flags(s);
        (sf.intersects(TypeFlags::STRING_LITERAL) && t == self.string)
            || (sf.intersects(TypeFlags::NUMBER_LITERAL) && t == self.number)
            || (sf.intersects(TypeFlags::BOOLEAN_LITERAL) && t == self.boolean)
    }

    fn is_type_closely_matched_by(&self, s: TypeId, t: TypeId) -> bool {
        let (a, b) = (self.ty(s), self.ty(t));
        if let (TypeData::Object(ObjectKind::Reference { target: x, .. }), TypeData::Object(ObjectKind::Reference { target: y, .. })) = (&a.data, &b.data)
            && x == y
        {
            return true;
        }
        matches!((&a.alias, &b.alias), (Some(x), Some(y)) if x.symbol == y.symbol)
    }

    fn infer_with_priority(&mut self, n: &mut State, ctx: &mut InferenceContext, source: TypeId, target: TypeId, p: Priority) {
        let save = n.priority;
        n.priority |= p;
        self.infer_from(n, ctx, source, target);
        n.priority = save;
    }

    fn infer_from_contravariant(&mut self, n: &mut State, ctx: &mut InferenceContext, source: TypeId, target: TypeId) {
        n.contravariant = !n.contravariant;
        self.infer_from(n, ctx, source, target);
        n.contravariant = !n.contravariant;
    }

    fn infer_from_type_arguments(&mut self, n: &mut State, ctx: &mut InferenceContext, sources: &[TypeId], targets: &[TypeId], variances: &[VarianceFlags]) {
        for i in 0..sources.len().min(targets.len()) {
            if variances.get(i).is_some_and(|v| v.variance() == VarianceFlags::CONTRAVARIANT) {
                self.infer_from_contravariant(n, ctx, sources[i], targets[i]);
            } else {
                self.infer_from(n, ctx, sources[i], targets[i]);
            }
        }
    }

    /// `inferToMultipleTypes`.
    fn infer_to_multiple_types(&mut self, n: &mut State, ctx: &mut InferenceContext, source: TypeId, targets: &[TypeId], target_flags: TypeFlags) {
        let mut count = 0;
        if target_flags.intersects(TypeFlags::UNION) {
            let mut naked = None;
            let sources = if self.flags(source).intersects(TypeFlags::UNION) { self.ty(source).types().to_vec() } else { vec![source] };
            let mut matched = vec![false; sources.len()];
            let mut circular = false;
            for &t in targets {
                if Self::inference_index(ctx, t).is_some() {
                    naked = Some(t);
                    count += 1;
                } else {
                    for (i, &s) in sources.iter().enumerate() {
                        let save = n.inference_priority;
                        n.inference_priority = P_MAX;
                        self.infer_from(n, ctx, s, t);
                        if n.inference_priority == n.priority {
                            matched[i] = true;
                        }
                        circular |= n.inference_priority == P_CIRCULARITY;
                        n.inference_priority = n.inference_priority.min(save);
                    }
                }
            }
            if count == 0 {
                return;
            }
            if count == 1 && !circular {
                let unmatched: Vec<TypeId> = sources.iter().zip(&matched).filter(|(_, m)| !**m).map(|(s, _)| *s).collect();
                if !unmatched.is_empty()
                    && let Some(v) = naked
                {
                    let u = self.get_union_type(&unmatched);
                    self.infer_from(n, ctx, u, v);
                    return;
                }
            }
        } else {
            for &t in targets {
                if Self::inference_index(ctx, t).is_some() {
                    count += 1;
                } else {
                    self.infer_from(n, ctx, source, t);
                }
            }
        }
        if (target_flags.intersects(TypeFlags::INTERSECTION) && count == 1) || (!target_flags.intersects(TypeFlags::INTERSECTION) && count > 0) {
            for &t in targets {
                if Self::inference_index(ctx, t).is_some() {
                    self.infer_with_priority(n, ctx, source, t, P_NAKED_TYPE_VARIABLE);
                }
            }
        }
    }

    /// `invokeOnce` around `inferFromObjectTypes`.
    fn invoke_once(&mut self, n: &mut State, ctx: &mut InferenceContext, source: TypeId, target: TypeId) {
        if let Some(status) = n.visited.get(&(source, target)) {
            n.inference_priority = n.inference_priority.min(*status);
            return;
        }
        n.visited.insert((source, target), P_CIRCULARITY);
        let save_priority = n.inference_priority;
        n.inference_priority = P_MAX;
        let save_expanding = n.expanding;
        n.source_stack.push(source);
        n.target_stack.push(target);
        let (sources, targets) = (n.source_stack.clone(), n.target_stack.clone());
        if self.is_deeply_nested_type(source, &sources, 2) {
            n.expanding |= 1;
        }
        if self.is_deeply_nested_type(target, &targets, 2) {
            n.expanding |= 2;
        }
        if n.expanding != 3 {
            self.infer_from_object_types(n, ctx, source, target);
        } else {
            n.inference_priority = P_CIRCULARITY;
        }
        n.source_stack.pop();
        n.target_stack.pop();
        n.expanding = save_expanding;
        n.visited.insert((source, target), n.inference_priority);
        n.inference_priority = n.inference_priority.min(save_priority);
    }

    /// `inferFromObjectTypes`.
    fn infer_from_object_types(&mut self, n: &mut State, ctx: &mut InferenceContext, source: TypeId, target: TypeId) {
        if let (TypeData::Object(ObjectKind::Reference { target: st, args: sa }), TypeData::Object(ObjectKind::Reference { target: tt, args: ta })) =
            (self.ty(source).data.clone(), self.ty(target).data.clone())
            && (st == tt || (self.array_element_type(source).is_some() && self.array_element_type(target).is_some()))
        {
            let variances = if st == tt { self.get_variances(st) } else { vec![VarianceFlags::COVARIANT] };
            self.infer_from_type_arguments(n, ctx, &sa, &ta, &variances);
            return;
        }
        // An array or a tuple into a tuple, position by position.
        if self.is_tuple_type(target) {
            let ta = self.type_arguments(target);
            if self.is_tuple_type(source) {
                let sa = self.type_arguments(source);
                for (s, t) in sa.iter().zip(&ta) {
                    self.infer_from(n, ctx, *s, *t);
                }
                return;
            }
            if let Some(e) = self.array_element_type(source) {
                for t in ta {
                    self.infer_from(n, ctx, e, t);
                }
                return;
            }
        }
        if let Some(te) = self.array_element_type(target)
            && self.is_tuple_type(source)
        {
            let sa = self.type_arguments(source);
            let u = self.get_union_type(&sa);
            self.infer_from(n, ctx, u, te);
            return;
        }
        // Properties, signatures and index signatures, member by member.
        let props = self.get_properties_of_type(target);
        for tp in props {
            let name = self.symbols.get(tp).name.clone();
            if let Some(sp) = self.get_property_of_type(source, &name) {
                let mut s = self.get_type_of_symbol(sp);
                let mut t = self.get_type_of_symbol(tp);
                if self.symbols.get(sp).flags.intersects(SymbolFlags::OPTIONAL) {
                    s = self.remove_undefined(s);
                }
                if self.symbols.get(tp).flags.intersects(SymbolFlags::OPTIONAL) {
                    t = self.remove_undefined(t);
                }
                self.infer_from(n, ctx, s, t);
            }
        }
        let sr = self.resolve_structured_type_members(source);
        let tr = self.resolve_structured_type_members(target);
        for (sigs_s, sigs_t) in [(&sr.call_signatures, &tr.call_signatures), (&sr.construct_signatures, &tr.construct_signatures)] {
            let (sl, tl) = (sigs_s.len(), sigs_t.len());
            if sl == 0 {
                continue;
            }
            for (i, t) in sigs_t.iter().enumerate() {
                let si = (sl + i).saturating_sub(tl).min(sl - 1);
                let s = self.get_base_signature(sigs_s[si]);
                let t = self.erased_signature(*t);
                self.infer_from_signature(n, ctx, s, t);
            }
        }
        // Index signatures: the source's own, or its properties' types
        // where its members stand for an index.
        for ti in &tr.index_infos {
            let mut prop_types = Vec::new();
            if self.ty(source).symbol.is_some_and(|s| self.symbols.get(s).flags.intersects(SymbolFlags::OBJECT_LITERAL | SymbolFlags::TYPE_LITERAL)) {
                for p in self.get_properties_of_type(source) {
                    prop_types.push(self.get_type_of_symbol(p));
                }
            }
            for si in &sr.index_infos {
                if si.key == ti.key || (ti.key == self.string && si.key == self.number) {
                    prop_types.push(si.value);
                }
            }
            if !prop_types.is_empty() {
                let u = self.get_union_type(&prop_types);
                self.infer_from(n, ctx, u, ti.value);
            }
        }
    }

    /// `inferFromSignature`: parameters contravariantly (both ways in a
    /// method), the return covariantly.
    fn infer_from_signature(&mut self, n: &mut State, ctx: &mut InferenceContext, source: SignatureId, target: SignatureId) {
        let save = n.bivariant;
        let method_like = self.signature(target).declaration.is_some_and(|d| match self.kind(d) {
            oxc_ast::AstKind::MethodDefinition(_) | oxc_ast::AstKind::TSMethodSignature(_) => true,
            oxc_ast::AstKind::Function(_) => matches!(self.sem(d.file).nodes().parent_kind(d.node), oxc_ast::AstKind::MethodDefinition(_)),
            _ => false,
        });
        n.bivariant = n.bivariant || method_like;
        for (s, t) in self.parameter_type_pairs(source, target) {
            self.infer_from_contravariant(n, ctx, s, t);
        }
        n.bivariant = save;
        // `applyToReturnTypes`: matching type predicates infer from their
        // types, everything else from the return types.
        if let Some(tp) = self.get_type_predicate_of_signature(target)
            && let Some(sp) = self.get_type_predicate_of_signature(source)
            && sp.kind == tp.kind
            && let (Some(st), Some(tt)) = (sp.ty, tp.ty)
        {
            self.infer_from(n, ctx, st, tt);
            return;
        }
        let tr = self.return_type_of_signature(target);
        if self.could_contain_type_variables(tr, &mut FxHashMap::default()) {
            let sr = self.return_type_of_signature(source);
            self.infer_from(n, ctx, sr, tr);
        }
    }

    /// `getBaseSignature`: each type parameter as its constraint.
    pub(crate) fn get_base_signature(&mut self, s: SignatureId) -> SignatureId {
        let params = self.signature(s).type_parameters.clone();
        if params.is_empty() {
            return s;
        }
        let targets: Vec<TypeId> = params.iter().map(|p| self.constraint_of_type_parameter(*p).unwrap_or(self.unknown)).collect();
        self.get_signature_instantiation(s, targets)
    }

    fn is_type_parameter_at_top_level(&self, t: TypeId, tp: TypeId) -> bool {
        t == tp
            || (self.flags(t).intersects(TypeFlags::UNION_OR_INTERSECTION) && self.ty(t).types().iter().any(|m| self.is_type_parameter_at_top_level(*m, tp)))
    }

    // ------------------------------------------------------ inferred types

    pub(crate) fn get_inferred_types(&mut self, ctx: &mut InferenceContext) -> Vec<TypeId> {
        (0..ctx.inferences.len()).map(|i| self.get_inferred_type(ctx, i)).collect()
    }

    /// `getInferredType`.
    pub(crate) fn get_inferred_type(&mut self, ctx: &mut InferenceContext, index: usize) -> TypeId {
        if let Some(t) = ctx.inferences[index].inferred {
            return t;
        }
        let info = ctx.inferences[index].clone();
        let mut inferred = None;
        let mut fallback = None;
        if let Some(sig) = ctx.signature {
            let covariant = if info.candidates.is_empty() { None } else { Some(self.covariant_inference(&info, sig)) };
            let contravariant = if info.contra_candidates.is_empty() { None } else { Some(self.contravariant_inference(&info)) };
            if covariant.is_some() || contravariant.is_some() {
                let prefer_covariant = match (covariant, contravariant) {
                    (Some(_), None) => true,
                    (Some(c), Some(_)) => {
                        !self.flags(c).intersects(TypeFlags::NEVER | TypeFlags::ANY)
                            && info.contra_candidates.clone().into_iter().any(|t| self.is_type_assignable_to(c, t))
                            && (0..ctx.inferences.len()).all(|j| {
                                let other = ctx.inferences[j].clone();
                                (j != index && self.constraint_of_type_parameter(other.type_parameter) != Some(info.type_parameter))
                                    || other.candidates.iter().all(|t| self.is_type_assignable_to(*t, c))
                            })
                    }
                    _ => false,
                };
                if prefer_covariant {
                    inferred = covariant;
                    fallback = contravariant;
                } else {
                    inferred = contravariant;
                    fallback = covariant;
                }
            } else if let Some(d) = self.default_of_type_parameter(info.type_parameter) {
                // Forward references in a default are `unknown`, and backward
                // ones what their parameters inferred.
                let all: Vec<TypeId> = ctx.inferences.iter().map(|i| i.type_parameter).collect();
                let forward = self.mapper(Mapper::Array { sources: all[index..].to_vec(), targets: vec![self.unknown; all.len() - index] });
                let non_fixing = self.non_fixing_mapper(ctx, index);
                let m = self.mapper(Mapper::Merged(forward, non_fixing));
                inferred = Some(self.instantiate_type(d, Some(m)));
            }
        } else if !info.candidates.is_empty() {
            inferred = Some(self.get_union_type_ex(&info.candidates, UnionReduction::Subtype, None, None));
        } else if !info.contra_candidates.is_empty() {
            inferred = Some(self.get_intersection_type(&info.contra_candidates, None));
        }
        ctx.inferences[index].inferred = Some(inferred.unwrap_or(self.unknown));
        if let Some(constraint) = self.constraint_of_type_parameter(info.type_parameter) {
            let non_fixing = self.non_fixing_mapper(ctx, ctx.inferences.len());
            let instantiated = self.instantiate_type(constraint, Some(non_fixing));
            if let Some(t) = inferred
                && !self.is_type_assignable_to(t, instantiated)
            {
                let filtered = if info.priority == P_RETURN_TYPE {
                    Some(self.map_type(t, |c, x| if c.is_type_assignable_to(x, instantiated) { x } else { c.never }))
                } else {
                    None
                };
                inferred = filtered.filter(|f| !self.flags(*f).intersects(TypeFlags::NEVER));
            }
            let result = match inferred {
                Some(t) => t,
                None => match fallback {
                    Some(f) if self.is_type_assignable_to(f, instantiated) => f,
                    _ => instantiated,
                },
            };
            ctx.inferences[index].inferred = Some(result);
        }
        ctx.inferences[index].inferred.expect("set above")
    }

    /// `nonFixingMapper`: the type parameters before `upto` to what they
    /// have inferred so far, through the mapper the inference happens under.
    /// `tsc`'s is lazy and only ever asked about those.
    fn non_fixing_mapper(&mut self, ctx: &mut InferenceContext, upto: usize) -> crate::mapper::MapperId {
        let sources: Vec<TypeId> = ctx.inferences[..upto].iter().map(|i| i.type_parameter).collect();
        let targets: Vec<TypeId> = (0..upto).map(|i| self.get_inferred_type(ctx, i)).collect();
        let m = self.mapper(Mapper::Array { sources, targets });
        match ctx.outer_mapper {
            Some(outer) => self.mapper(Mapper::Composite(m, outer)),
            None => m,
        }
    }

    /// `getCovariantInference`.
    fn covariant_inference(&mut self, info: &InferenceInfo, sig: SignatureId) -> TypeId {
        let candidates = self.union_object_and_array_literal_candidates(&info.candidates);
        let primitive_constraint = self.has_primitive_constraint(info.type_parameter);
        let at_top_level_in_return = {
            let r = self.return_type_of_signature(sig);
            self.is_type_parameter_at_top_level(r, info.type_parameter)
        };
        let widen = !primitive_constraint && info.top_level && (info.is_fixed || !at_top_level_in_return);
        let base: Vec<TypeId> = if primitive_constraint {
            candidates.iter().map(|c| self.get_regular_type(*c)).collect()
        } else if widen {
            candidates.iter().map(|c| self.get_widened_literal_type(*c)).collect()
        } else {
            candidates
        };
        if info.priority & P_IMPLIES_COMBINATION != 0 {
            self.get_union_type_ex(&base, UnionReduction::Subtype, None, None)
        } else {
            self.get_common_supertype(&base)
        }
    }

    fn contravariant_inference(&mut self, info: &InferenceInfo) -> TypeId {
        if info.priority & P_IMPLIES_COMBINATION != 0 {
            return self.get_intersection_type(&info.contra_candidates, None);
        }
        self.get_common_subtype(&info.contra_candidates)
    }

    fn union_object_and_array_literal_candidates(&mut self, candidates: &[TypeId]) -> Vec<TypeId> {
        if candidates.len() < 2 {
            return candidates.to_vec();
        }
        let literal = |c: &Self, t: TypeId| c.object_flags(t).intersects(ObjectFlags::OBJECT_LITERAL | ObjectFlags::ARRAY_LITERAL);
        let literals: Vec<TypeId> = candidates.iter().copied().filter(|t| literal(self, *t)).collect();
        if literals.is_empty() {
            return candidates.to_vec();
        }
        let union = self.get_union_type_ex(&literals, UnionReduction::Subtype, None, None);
        let mut out: Vec<TypeId> = candidates.iter().copied().filter(|t| !literal(self, *t)).collect();
        out.push(union);
        out
    }

    fn has_primitive_constraint(&mut self, tp: TypeId) -> bool {
        match self.constraint_of_type_parameter(tp) {
            Some(c) => self.maybe_type_of_kind(c, TypeFlags::PRIMITIVE | TypeFlags::INDEX | TypeFlags::TEMPLATE_LITERAL | TypeFlags::STRING_MAPPING),
            None => false,
        }
    }

    /// `getCommonSupertype`: the literals of one base as their union,
    /// otherwise the leftmost type every other is a subtype of, the
    /// nullable parts kept aside.
    pub(crate) fn get_common_supertype(&mut self, types: &[TypeId]) -> TypeId {
        if types.len() == 1 {
            return types[0];
        }
        let primary: Vec<TypeId> = types.iter().map(|t| self.filter_type(*t, |c, u| !c.flags(u).intersects(TypeFlags::NULLABLE))).collect();
        let supertype = if self.literal_types_with_same_base_type(&primary) { self.get_union_type(&primary) } else { self.single_common_supertype(&primary) };
        if primary == types {
            return supertype;
        }
        let mut nullable = TypeFlags::NONE;
        for t in types {
            let f = self.flags(*t);
            nullable |= f & TypeFlags::NULLABLE;
            if f.intersects(TypeFlags::UNION) {
                for m in self.ty(*t).types() {
                    nullable |= self.flags(*m) & TypeFlags::NULLABLE;
                }
            }
        }
        let mut parts = vec![supertype];
        if nullable.intersects(TypeFlags::NULL) {
            parts.push(self.null);
        }
        if nullable.intersects(TypeFlags::UNDEFINED) {
            parts.push(self.undefined);
        }
        self.get_union_type(&parts)
    }

    fn literal_types_with_same_base_type(&mut self, types: &[TypeId]) -> bool {
        let mut common: Option<TypeId> = None;
        for &t in types {
            if self.flags(t).intersects(TypeFlags::NEVER) {
                continue;
            }
            let base = self.base_type_of_literal(t);
            match common {
                None => common = Some(base),
                Some(c) if base == t || base != c => return false,
                _ => {}
            }
        }
        true
    }

    /// `getBaseTypeOfLiteralType`.
    pub(crate) fn base_type_of_literal(&mut self, t: TypeId) -> TypeId {
        let f = self.flags(t);
        if f.intersects(TypeFlags::STRING_LITERAL) {
            self.string
        } else if f.intersects(TypeFlags::NUMBER_LITERAL) {
            self.number
        } else if f.intersects(TypeFlags::BIG_INT_LITERAL) {
            self.bigint
        } else if f.intersects(TypeFlags::BOOLEAN_LITERAL) {
            self.boolean
        } else if f.intersects(TypeFlags::UNION) {
            self.map_type(t, |c, m| c.base_type_of_literal(m))
        } else {
            t
        }
    }

    fn single_common_supertype(&mut self, types: &[TypeId]) -> TypeId {
        let mut candidate: Option<TypeId> = None;
        for &t in types {
            match candidate {
                None => candidate = Some(t),
                Some(c) if self.is_type_strict_subtype_of(c, t) => candidate = Some(t),
                _ => {}
            }
        }
        let c = candidate.unwrap_or(self.unknown);
        if types.iter().all(|t| *t == c || self.is_type_strict_subtype_of(*t, c)) {
            return c;
        }
        let mut candidate: Option<TypeId> = None;
        for &t in types {
            match candidate {
                None => candidate = Some(t),
                Some(c) if self.is_type_subtype_of(c, t) => candidate = Some(t),
                _ => {}
            }
        }
        candidate.unwrap_or(self.unknown)
    }

    fn get_common_subtype(&mut self, types: &[TypeId]) -> TypeId {
        let mut candidate: Option<TypeId> = None;
        for &t in types {
            match candidate {
                None => candidate = Some(t),
                Some(c) if self.is_type_subtype_of(t, c) => candidate = Some(t),
                _ => {}
            }
        }
        candidate.unwrap_or(self.unknown)
    }
}
