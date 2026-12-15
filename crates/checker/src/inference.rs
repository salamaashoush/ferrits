//! `inference.go`: type argument inference. An inference context holds one
//! `InferenceInfo` per type parameter; `inferTypes` walks a source type
//! against a target type in step and files every source that reaches a type
//! parameter as a covariant or contravariant candidate at the walk's
//! priority; `getInferredType` turns the candidates into one type.
//!
//! Contexts and infos live in an arena on the checker, because a context's
//! mappers are live: `Mapper::Fixing` and `Mapper::NonFixing` answer what a
//! type parameter has inferred at the moment they are asked, and the fixing
//! one closes it to further inference, as `newInferenceTypeMapper` does.

use std::rc::Rc;
use rustc_hash::FxHashMap;

use crate::arrays::end_element_count;
use crate::checker::{Checker, UnionReduction};
use crate::mapper::{Mapper, MapperId};
use crate::relater::{Relation, VarianceFlags};
use crate::symbol::{CheckFlags, Decl, Symbol, SymbolFlags, SymbolId};
use crate::types::*;

/// `InferencePriority`. Lower is stronger.
pub(crate) type Priority = i32;
pub(crate) const P_NONE: Priority = 0;
pub(crate) const P_NAKED_TYPE_VARIABLE: Priority = 1 << 0;
pub(crate) const P_SPECULATIVE_TUPLE: Priority = 1 << 1;
pub(crate) const P_SUBSTITUTE_SOURCE: Priority = 1 << 2;
pub(crate) const P_HOMOMORPHIC_MAPPED_TYPE: Priority = 1 << 3;
pub(crate) const P_PARTIAL_HOMOMORPHIC_MAPPED_TYPE: Priority = 1 << 4;
pub(crate) const P_MAPPED_TYPE_CONSTRAINT: Priority = 1 << 5;
pub(crate) const P_CONTRAVARIANT_CONDITIONAL: Priority = 1 << 6;
pub(crate) const P_RETURN_TYPE: Priority = 1 << 7;
pub(crate) const P_LITERAL_KEYOF: Priority = 1 << 8;
pub(crate) const P_NO_CONSTRAINTS: Priority = 1 << 9;
pub(crate) const P_ALWAYS_STRICT: Priority = 1 << 10;
const P_MAX: Priority = 1 << 11;
const P_CIRCULARITY: Priority = -1;
const P_IMPLIES_COMBINATION: Priority = P_RETURN_TYPE | P_MAPPED_TYPE_CONSTRAINT | P_LITERAL_KEYOF;

/// `InferenceFlags`.
pub(crate) const IF_NONE: u8 = 0;
pub(crate) const IF_NO_DEFAULT: u8 = 1 << 0;
pub(crate) const IF_ANY_DEFAULT: u8 = 1 << 1;
pub(crate) const IF_SKIPPED_GENERIC_FUNCTION: u8 = 1 << 2;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) struct InfoId(u32);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub struct InferenceContextId(pub u32);

/// `InferenceInfo`.
#[derive(Clone, Debug)]
pub(crate) struct InferenceInfo {
    pub type_parameter: TypeId,
    pub candidates: Vec<TypeId>,
    pub contra_candidates: Vec<TypeId>,
    pub inferred: Option<TypeId>,
    pub priority: Priority,
    pub top_level: bool,
    pub is_fixed: bool,
    pub implied_arity: Option<usize>,
}

impl InferenceInfo {
    fn new(tp: TypeId) -> Self {
        InferenceInfo {
            type_parameter: tp,
            candidates: Vec::new(),
            contra_candidates: Vec::new(),
            inferred: None,
            priority: P_MAX,
            top_level: true,
            is_fixed: false,
            implied_arity: None,
        }
    }
}

/// `InferenceContext`.
#[derive(Clone, Debug)]
pub(crate) struct InferenceContext {
    pub inferences: Vec<InfoId>,
    pub signature: Option<SignatureId>,
    pub flags: u8,
    /// The relation `compareTypes` checks a constraint by; `None` is
    /// assignability.
    pub compare: Option<Relation>,
    pub mapper: MapperId,
    pub non_fixing_mapper: MapperId,
    pub intra_expression_sites: Vec<(Decl, TypeId)>,
    /// What was inferred from the call's contextual type alone, which a
    /// contextual type inside the arguments is instantiated with.
    pub return_mapper: Option<MapperId>,
    pub outer_return_mapper: Option<MapperId>,
    /// Type parameters of generic function arguments the result takes on.
    pub inferred_type_parameters: Vec<TypeId>,
}

/// Everything inference keeps between calls.
#[derive(Default)]
pub(crate) struct InferenceArena {
    infos: Vec<InferenceInfo>,
    contexts: Vec<InferenceContext>,
    reverse_homomorphic: FxHashMap<(TypeId, TypeId, TypeId), Option<TypeId>>,
    reverse_mapped: FxHashMap<(TypeId, TypeId, TypeId), Option<TypeId>>,
    reverse_source_stack: Vec<TypeId>,
    reverse_target_stack: Vec<TypeId>,
    reverse_expanding: u8,
}

/// `InferenceState`: one `inferTypes` walk.
struct State {
    ctx: Option<InferenceContextId>,
    inferences: Vec<InfoId>,
    original_target: TypeId,
    priority: Priority,
    inference_priority: Priority,
    contravariant: bool,
    bivariant: bool,
    expanding: u8,
    propagation_type: Option<TypeId>,
    visited: FxHashMap<(TypeId, TypeId), Priority>,
    source_stack: Vec<TypeId>,
    target_stack: Vec<TypeId>,
}

#[derive(Clone, Copy)]
enum Action {
    Conditional,
    GenericMapped,
    Object,
}

impl Checker<'_> {
    pub(crate) fn inference_info(&self, i: InfoId) -> &InferenceInfo {
        &self.inference.infos[i.0 as usize]
    }

    pub(crate) fn inference_info_mut(&mut self, i: InfoId) -> &mut InferenceInfo {
        &mut self.inference.infos[i.0 as usize]
    }

    fn info(&self, i: InfoId) -> &InferenceInfo {
        &self.inference.infos[i.0 as usize]
    }

    fn info_mut(&mut self, i: InfoId) -> &mut InferenceInfo {
        &mut self.inference.infos[i.0 as usize]
    }

    pub(crate) fn inference_context(&self, ctx: InferenceContextId) -> &InferenceContext {
        &self.inference.contexts[ctx.0 as usize]
    }

    pub(crate) fn inference_context_mut(&mut self, ctx: InferenceContextId) -> &mut InferenceContext {
        &mut self.inference.contexts[ctx.0 as usize]
    }

    fn new_info(&mut self, info: InferenceInfo) -> InfoId {
        self.inference.infos.push(info);
        InfoId((self.inference.infos.len() - 1) as u32)
    }

    /// `newInferenceContext`.
    pub(crate) fn new_inference_context(
        &mut self,
        params: &[TypeId],
        signature: Option<SignatureId>,
        flags: u8,
        compare: Option<Relation>,
    ) -> InferenceContextId {
        let infos: Vec<InfoId> = params.iter().map(|p| self.new_info(InferenceInfo::new(*p))).collect();
        self.new_inference_context_worker(infos, signature, flags, compare)
    }

    fn new_inference_context_worker(
        &mut self,
        inferences: Vec<InfoId>,
        signature: Option<SignatureId>,
        flags: u8,
        compare: Option<Relation>,
    ) -> InferenceContextId {
        let id = InferenceContextId(self.inference.contexts.len() as u32);
        let mapper = self.mapper(Mapper::Fixing(id));
        let non_fixing_mapper = self.mapper(Mapper::NonFixing(id));
        self.inference.contexts.push(InferenceContext {
            inferences,
            signature,
            flags,
            compare,
            mapper,
            non_fixing_mapper,
            intra_expression_sites: Vec::new(),
            return_mapper: None,
            outer_return_mapper: None,
            inferred_type_parameters: Vec::new(),
        });
        id
    }

    /// `hasInferenceCandidates`.
    pub(crate) fn has_inference_candidates(&self, info: InfoId) -> bool {
        let i = self.info(info);
        !i.candidates.is_empty() || !i.contra_candidates.is_empty()
    }

    /// `hasInferenceCandidatesOrDefault`.
    pub(crate) fn has_inference_candidates_or_default(&mut self, info: InfoId) -> bool {
        let tp = self.info(info).type_parameter;
        self.has_inference_candidates(info) || self.default_of_type_parameter(tp).is_some()
    }

    /// `cloneInferenceContext`.
    pub(crate) fn clone_inference_context(&mut self, ctx: Option<InferenceContextId>, extra_flags: u8) -> Option<InferenceContextId> {
        let ctx = ctx?;
        let c = self.inference_context(ctx).clone();
        let infos: Vec<InfoId> = c
            .inferences
            .iter()
            .map(|i| {
                let mut cloned = self.info(*i).clone();
                if !cloned.is_fixed {
                    cloned.inferred = None;
                }
                self.new_info(cloned)
            })
            .collect();
        Some(self.new_inference_context_worker(infos, c.signature, c.flags | extra_flags, c.compare))
    }

    /// `cloneInferredPartOfContext`.
    pub(crate) fn clone_inferred_part_of_context(&mut self, ctx: InferenceContextId) -> Option<InferenceContextId> {
        let c = self.inference_context(ctx).clone();
        let inferred: Vec<InfoId> = c.inferences.iter().copied().filter(|i| self.has_inference_candidates(*i)).collect();
        if inferred.is_empty() {
            return None;
        }
        let infos: Vec<InfoId> = inferred.iter().map(|i| self.new_info(self.info(*i).clone())).collect();
        Some(self.new_inference_context_worker(infos, c.signature, c.flags, c.compare))
    }

    /// `createOuterReturnMapper`.
    pub(crate) fn create_outer_return_mapper(&mut self, ctx: InferenceContextId) -> MapperId {
        if let Some(m) = self.inference_context(ctx).outer_return_mapper {
            return m;
        }
        let clone = self.clone_inference_context(Some(ctx), IF_NONE).expect("a context to clone");
        let mut mapper = self.inference_context(clone).mapper;
        if let Some(r) = self.inference_context(ctx).return_mapper {
            mapper = self.mapper(Mapper::Merged(r, mapper));
        }
        self.inference_context_mut(ctx).outer_return_mapper = Some(mapper);
        mapper
    }

    /// What `Mapper::Fixing` and `Mapper::NonFixing` answer
    /// (`newInferenceTypeMapper`).
    pub(crate) fn map_through_inference(&mut self, ctx: InferenceContextId, t: TypeId, fixing: bool) -> TypeId {
        let infos = self.inference_context(ctx).inferences.clone();
        for (i, info) in infos.iter().enumerate() {
            if self.info(*info).type_parameter == t {
                if fixing && !self.info(*info).is_fixed {
                    self.infer_from_intra_expression_sites(ctx);
                    self.clear_cached_inferences(Some(ctx), &infos);
                    self.info_mut(*info).is_fixed = true;
                }
                return self.get_inferred_type(ctx, i);
            }
        }
        t
    }

    /// `newBackreferenceMapper`: the type parameters from `index` on, each
    /// as `unknown`.
    fn backreference_mapper(&mut self, ctx: InferenceContextId, index: usize) -> MapperId {
        let infos = self.inference_context(ctx).inferences.clone();
        let sources: Vec<TypeId> = infos[index..].iter().map(|i| self.info(*i).type_parameter).collect();
        let targets = vec![self.unknown; sources.len()];
        self.mapper(Mapper::Array { sources, targets })
    }

    fn clear_cached_inferences(&mut self, ctx: Option<InferenceContextId>, infos: &[InfoId]) {
        for i in infos {
            let info = self.info_mut(*i);
            if !info.is_fixed {
                info.inferred = None;
            }
        }
        if let Some(ctx) = ctx {
            self.inference_context_mut(ctx).outer_return_mapper = None;
        }
    }

    /// `inferFromIntraExpressionSites`.
    fn infer_from_intra_expression_sites(&mut self, ctx: InferenceContextId) {
        let sites = std::mem::take(&mut self.inference_context_mut(ctx).intra_expression_sites);
        for (node, t) in sites {
            if let Some(contextual) = self.get_contextual_type(node.file, node.node) {
                self.infer_types(ctx, t, contextual, P_NONE, false);
            }
        }
    }

    // ------------------------------------------------------------ inferTypes

    /// `inferTypes` into a context's inferences.
    pub(crate) fn infer_types(&mut self, ctx: InferenceContextId, source: TypeId, target: TypeId, priority: Priority, contravariant: bool) {
        let infos = self.inference_context(ctx).inferences.clone();
        self.infer_types_into(Some(ctx), infos, source, target, priority, contravariant);
    }

    /// `inferTypes`.
    fn infer_types_into(
        &mut self,
        ctx: Option<InferenceContextId>,
        inferences: Vec<InfoId>,
        source: TypeId,
        target: TypeId,
        priority: Priority,
        contravariant: bool,
    ) {
        let mut n = State {
            ctx,
            inferences,
            original_target: target,
            priority,
            inference_priority: P_MAX,
            contravariant,
            bivariant: false,
            expanding: 0,
            propagation_type: None,
            visited: FxHashMap::default(),
            source_stack: Vec::new(),
            target_stack: Vec::new(),
        };
        self.infer_from_types(&mut n, source, target);
    }

    /// `getInferenceInfoForType`.
    fn inference_info_for_type(&self, n: &State, t: TypeId) -> Option<InfoId> {
        if !self.flags(t).intersects(TypeFlags::TYPE_VARIABLE) {
            return None;
        }
        n.inferences.iter().copied().find(|i| self.info(*i).type_parameter == t)
    }

    /// `isNoInferType`.
    pub(crate) fn is_no_infer_type(&self, t: TypeId) -> bool {
        matches!(self.ty(t).data, TypeData::Substitution { constraint, .. } if self.flags(constraint).intersects(TypeFlags::UNKNOWN))
    }

    /// `inferFromTypes`.
    fn infer_from_types(&mut self, n: &mut State, source: TypeId, target: TypeId) {
        if !self.could_contain_type_variables(target) || self.is_no_infer_type(target) {
            return;
        }
        if source == self.wildcard {
            let save = n.propagation_type;
            n.propagation_type = Some(source);
            self.infer_from_types(n, target, target);
            n.propagation_type = save;
            return;
        }
        if let (Some(sa), Some(ta)) = (self.ty(source).alias.clone(), self.ty(target).alias.clone())
            && sa.symbol == ta.symbol
        {
            if !sa.args.is_empty() || !ta.args.is_empty() {
                let params = self.links(sa.symbol).type_parameters.clone();
                let sources = self.fill_missing_type_arguments(&params, sa.args);
                let targets = self.fill_missing_type_arguments(&params, ta.args);
                let variances = self.get_alias_variances(sa.symbol);
                self.infer_from_type_arguments(n, &sources, &targets, &variances);
            }
            return;
        }
        if source == target && self.flags(source).intersects(TypeFlags::UNION_OR_INTERSECTION) {
            for t in self.ty(source).types().to_vec() {
                self.infer_from_types(n, t, t);
            }
            return;
        }
        let mut source = source;
        let mut target = target;
        if self.flags(target).intersects(TypeFlags::UNION) {
            let sources = if self.flags(source).intersects(TypeFlags::UNION) { self.ty(source).types().to_vec() } else { vec![source] };
            let targets = self.ty(target).types().to_vec();
            let (temp_sources, temp_targets) = self.infer_from_matching_types(n, sources, targets, Self::is_type_or_base_identical_to, false);
            let (sources, targets) = self.infer_from_matching_types(n, temp_sources, temp_targets, Self::is_type_closely_matched_by, true);
            if targets.is_empty() {
                return;
            }
            target = self.get_union_type(&targets);
            if sources.is_empty() {
                self.infer_with_priority(n, source, target, P_NAKED_TYPE_VARIABLE);
                return;
            }
            source = self.get_union_type(&sources);
        } else if self.flags(target).intersects(TypeFlags::INTERSECTION)
            && !self.ty(target).types().to_vec().into_iter().all(|t| self.is_non_generic_object_type(t))
            && !self.flags(source).intersects(TypeFlags::UNION)
        {
            let sources = if self.flags(source).intersects(TypeFlags::INTERSECTION) { self.ty(source).types().to_vec() } else { vec![source] };
            let targets = self.ty(target).types().to_vec();
            let (sources, targets) = self.infer_from_matching_types(n, sources, targets, Self::is_type_identical_to, false);
            if sources.is_empty() || targets.is_empty() {
                return;
            }
            source = self.get_intersection_type(&sources, None);
            target = self.get_intersection_type(&targets, None);
        }
        if self.flags(target).intersects(TypeFlags::INDEXED_ACCESS | TypeFlags::SUBSTITUTION) {
            if self.is_no_infer_type(target) {
                return;
            }
            target = self.actual_type_variable(target);
        }
        if self.flags(target).intersects(TypeFlags::TYPE_VARIABLE) {
            if let Some(info) = self.inference_info_for_type(n, target) {
                if self.object_flags(source).intersects(ObjectFlags::NON_INFERRABLE_TYPE) {
                    return;
                }
                if !self.info(info).is_fixed {
                    let candidate = n.propagation_type.unwrap_or(source);
                    if n.priority < self.info(info).priority {
                        let i = self.info_mut(info);
                        i.candidates.clear();
                        i.contra_candidates.clear();
                        i.top_level = true;
                        i.priority = n.priority;
                    }
                    if n.priority == self.info(info).priority {
                        if n.contravariant && !n.bivariant {
                            if !self.info(info).contra_candidates.contains(&candidate) {
                                self.info_mut(info).contra_candidates.push(candidate);
                                let all = n.inferences.clone();
                                self.clear_cached_inferences(n.ctx, &all);
                            }
                        } else if !self.info(info).candidates.contains(&candidate) {
                            self.info_mut(info).candidates.push(candidate);
                            let all = n.inferences.clone();
                            self.clear_cached_inferences(n.ctx, &all);
                        }
                    }
                    if n.priority & P_RETURN_TYPE == 0
                        && self.flags(target).intersects(TypeFlags::TYPE_PARAMETER)
                        && self.info(info).top_level
                        && !self.is_type_parameter_at_top_level(n.original_target, target, 0)
                    {
                        self.info_mut(info).top_level = false;
                        let all = n.inferences.clone();
                        self.clear_cached_inferences(n.ctx, &all);
                    }
                }
                n.inference_priority = n.inference_priority.min(n.priority);
                return;
            }
            let simplified = self.get_simplified_type(target, false);
            if simplified != target {
                self.infer_from_types(n, source, simplified);
            } else if let TypeData::IndexedAccess { object, index, .. } = self.ty(target).data {
                let index = self.get_simplified_type(index, false);
                if self.flags(index).intersects(TypeFlags::INSTANTIABLE) {
                    let object = self.get_simplified_type(object, false);
                    if let Some(s) = self.distribute_index_over_object_type(object, index, false)
                        && s != target
                    {
                        self.infer_from_types(n, source, s);
                    }
                }
            }
        }
        let (sf, tf) = (self.flags(source), self.flags(target));
        let (sd, td) = (self.ty(source).data.clone(), self.ty(target).data.clone());
        // Not where both are deferred: those are inferred between as object
        // types further down, under `invokeOnce`'s guard.
        if let (Some(st), Some(tt)) = (self.reference_target(source), self.reference_target(target))
            && (st == tt || (self.is_array_type(source) && self.is_array_type(target)))
            && (self.is_non_deferred_type_reference(source) || self.is_non_deferred_type_reference(target))
        {
            let (sa, ta) = (self.type_arguments(source), self.type_arguments(target));
            let variances = self.get_variances(st);
            self.infer_from_type_arguments(n, &sa, &ta, &variances);
        } else if let (TypeData::Index { target: s }, TypeData::Index { target: t }) = (&sd, &td) {
            self.infer_from_contravariant_types(n, *s, *t);
        } else if (crate::flow::is_literal_type(self, source) || sf.intersects(TypeFlags::STRING))
            && let TypeData::Index { target: t } = td
        {
            let empty = self.create_empty_object_type_from_string_literal(source);
            let save = n.priority;
            n.priority |= P_LITERAL_KEYOF;
            self.infer_from_contravariant_types(n, empty, t);
            n.priority = save;
        } else if let (TypeData::IndexedAccess { object: so, index: si, .. }, TypeData::IndexedAccess { object: to, index: ti, .. }) = (&sd, &td) {
            self.infer_from_types(n, *so, *to);
            self.infer_from_types(n, *si, *ti);
        } else if let (TypeData::StringMapping { symbol: ss, target: st }, TypeData::StringMapping { symbol: ts, target: tt }) = (&sd, &td) {
            if ss == ts {
                self.infer_from_types(n, *st, *tt);
            }
        } else if let TypeData::Substitution { base, .. } = sd {
            self.infer_from_types(n, base, target);
            let i = self.substitution_intersection(source);
            self.infer_with_priority(n, i, target, P_SUBSTITUTE_SOURCE);
        } else if tf.intersects(TypeFlags::CONDITIONAL) {
            self.invoke_once(n, source, target, Action::Conditional);
        } else if tf.intersects(TypeFlags::UNION_OR_INTERSECTION) {
            let targets = self.ty(target).types().to_vec();
            self.infer_to_multiple_types(n, source, &targets, tf);
        } else if sf.intersects(TypeFlags::UNION) {
            for s in self.ty(source).types().to_vec() {
                self.infer_from_types(n, s, target);
            }
        } else if tf.intersects(TypeFlags::TEMPLATE_LITERAL) {
            self.infer_to_template_literal_type(n, source, target);
        } else {
            let mut source = self.get_reduced_type(source);
            if self.is_generic_mapped_type(source) && self.is_generic_mapped_type(target) {
                self.invoke_once(n, source, target, Action::GenericMapped);
            }
            if !(n.priority & P_NO_CONSTRAINTS != 0 && self.flags(source).intersects(TypeFlags::INTERSECTION | TypeFlags::INSTANTIABLE)) {
                let apparent = self.apparent_type(source);
                if apparent != source && !self.flags(apparent).intersects(TypeFlags::OBJECT | TypeFlags::INTERSECTION) {
                    self.infer_from_types(n, apparent, target);
                    return;
                }
                source = apparent;
            }
            if self.flags(source).intersects(TypeFlags::OBJECT | TypeFlags::INTERSECTION) {
                self.invoke_once(n, source, target, Action::Object);
            }
        }
    }

    fn infer_from_type_arguments(&mut self, n: &mut State, sources: &[TypeId], targets: &[TypeId], variances: &[VarianceFlags]) {
        for i in 0..sources.len().min(targets.len()) {
            if variances.get(i).is_some_and(|v| v.variance() == VarianceFlags::CONTRAVARIANT) {
                self.infer_from_contravariant_types(n, sources[i], targets[i]);
            } else {
                self.infer_from_types(n, sources[i], targets[i]);
            }
        }
    }

    fn infer_with_priority(&mut self, n: &mut State, source: TypeId, target: TypeId, p: Priority) {
        let save = n.priority;
        n.priority |= p;
        self.infer_from_types(n, source, target);
        n.priority = save;
    }

    fn infer_from_contravariant_types(&mut self, n: &mut State, source: TypeId, target: TypeId) {
        n.contravariant = !n.contravariant;
        self.infer_from_types(n, source, target);
        n.contravariant = !n.contravariant;
    }

    /// `invokeOnce`: an action once per pair, stopping where both sides
    /// recurse.
    fn invoke_once(&mut self, n: &mut State, source: TypeId, target: TypeId, action: Action) {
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
            match action {
                Action::Conditional => self.infer_to_conditional_type(n, source, target),
                Action::GenericMapped => self.infer_from_generic_mapped_types(n, source, target),
                Action::Object => self.infer_from_object_types(n, source, target),
            }
        } else {
            n.inference_priority = P_CIRCULARITY;
        }
        n.target_stack.pop();
        n.source_stack.pop();
        n.expanding = save_expanding;
        n.visited.insert((source, target), n.inference_priority);
        n.inference_priority = n.inference_priority.min(save_priority);
    }

    /// `inferFromMatchingTypes`.
    fn infer_from_matching_types(
        &mut self,
        n: &mut State,
        sources: Vec<TypeId>,
        targets: Vec<TypeId>,
        matches: fn(&mut Self, TypeId, TypeId) -> bool,
        sort: bool,
    ) -> (Vec<TypeId>, Vec<TypeId>) {
        let mut matched_sources: Vec<TypeId> = Vec::new();
        let mut matched_targets: Vec<TypeId> = Vec::new();
        for &t in &targets {
            for &s in &sources {
                if matches(self, s, t) {
                    if !sort {
                        self.infer_from_types(n, s, t);
                    }
                    if !matched_sources.contains(&s) {
                        matched_sources.push(s);
                    }
                    if !matched_targets.contains(&t) {
                        matched_targets.push(t);
                    }
                }
            }
        }
        if sort {
            matched_targets.sort_by(|a, b| self.compare_types_and_depth(*a, *b));
            for &t in &matched_targets {
                for &s in &matched_sources {
                    if matches(self, s, t) {
                        self.infer_from_types(n, s, t);
                    }
                }
            }
        }
        let sources = sources.into_iter().filter(|s| !matched_sources.contains(s)).collect();
        let targets = targets.into_iter().filter(|t| !matched_targets.contains(t)).collect();
        (sources, targets)
    }

    /// `compareTypesAndDepth`: deeper generic instantiations first.
    fn compare_types_and_depth(&mut self, a: TypeId, b: TypeId) -> std::cmp::Ordering {
        let (da, db) = (self.type_depth(a, 3), self.type_depth(b, 3));
        db.cmp(&da).then_with(|| self.compare_types(a, b))
    }

    /// `getTypeDepth`.
    fn type_depth(&mut self, t: TypeId, max_depth: u32) -> u32 {
        if max_depth == 0 {
            return 0;
        }
        if let Some(a) = &self.ty(t).alias
            && !a.args.is_empty()
        {
            let args = a.args.clone();
            return self.type_list_depth(&args, max_depth - 1) + 1;
        }
        let args = self.type_arguments(t);
        if !args.is_empty() {
            return self.type_list_depth(&args, max_depth - 1) + 1;
        }
        if self.flags(t).intersects(TypeFlags::UNION_OR_INTERSECTION) {
            let types = self.ty(t).types().to_vec();
            return self.type_list_depth(&types, max_depth);
        }
        0
    }

    /// `getTypeListDepth`.
    fn type_list_depth(&mut self, types: &[TypeId], max_depth: u32) -> u32 {
        types.iter().map(|t| self.type_depth(*t, max_depth)).max().unwrap_or(0)
    }

    /// `inferToMultipleTypes`.
    fn infer_to_multiple_types(&mut self, n: &mut State, source: TypeId, targets: &[TypeId], target_flags: TypeFlags) {
        let mut count = 0;
        if target_flags.intersects(TypeFlags::UNION) {
            let mut naked = None;
            let sources = if self.flags(source).intersects(TypeFlags::UNION) { self.ty(source).types().to_vec() } else { vec![source] };
            let mut matched = vec![false; sources.len()];
            let mut circularity = false;
            for &t in targets {
                if self.inference_info_for_type(n, t).is_some() {
                    naked = Some(t);
                    count += 1;
                } else {
                    for (i, &s) in sources.iter().enumerate() {
                        let save = n.inference_priority;
                        n.inference_priority = P_MAX;
                        self.infer_from_types(n, s, t);
                        if n.inference_priority == n.priority {
                            matched[i] = true;
                        }
                        circularity = circularity || n.inference_priority == P_CIRCULARITY;
                        n.inference_priority = n.inference_priority.min(save);
                    }
                }
            }
            if count == 0 {
                if let Some(v) = self.single_type_variable_from_intersection_types(n, targets) {
                    self.infer_with_priority(n, source, v, P_NAKED_TYPE_VARIABLE);
                }
                return;
            }
            if count == 1 && !circularity {
                let unmatched: Vec<TypeId> = sources.iter().zip(&matched).filter(|(_, m)| !**m).map(|(s, _)| *s).collect();
                if !unmatched.is_empty()
                    && let Some(v) = naked
                {
                    let u = self.get_union_type(&unmatched);
                    self.infer_from_types(n, u, v);
                    return;
                }
            }
        } else {
            for &t in targets {
                if self.inference_info_for_type(n, t).is_some() {
                    count += 1;
                } else {
                    self.infer_from_types(n, source, t);
                }
            }
        }
        if (target_flags.intersects(TypeFlags::INTERSECTION) && count == 1) || (!target_flags.intersects(TypeFlags::INTERSECTION) && count > 0) {
            for &t in targets {
                if self.inference_info_for_type(n, t).is_some() {
                    self.infer_with_priority(n, source, t, P_NAKED_TYPE_VARIABLE);
                }
            }
        }
    }

    /// `getSingleTypeVariableFromIntersectionTypes`.
    fn single_type_variable_from_intersection_types(&self, n: &State, types: &[TypeId]) -> Option<TypeId> {
        let mut v: Option<TypeId> = None;
        for &t in types {
            if !self.flags(t).intersects(TypeFlags::INTERSECTION) {
                return None;
            }
            let found = self.ty(t).types().iter().copied().find(|x| self.inference_info_for_type(n, *x).is_some())?;
            if v.is_some_and(|x| x != found) {
                return None;
            }
            v = Some(found);
        }
        v
    }

    /// `inferToConditionalType`.
    fn infer_to_conditional_type(&mut self, n: &mut State, source: TypeId, target: TypeId) {
        if let (TypeData::Conditional { check: sc, extends: se, .. }, TypeData::Conditional { check: tc, extends: te, .. }) =
            (self.ty(source).data.clone(), self.ty(target).data.clone())
        {
            self.infer_from_types(n, sc, tc);
            self.infer_from_types(n, se, te);
            let (a, b) = (self.true_type_from_conditional_type(source), self.true_type_from_conditional_type(target));
            self.infer_from_types(n, a, b);
            let (a, b) = (self.false_type_from_conditional_type(source), self.false_type_from_conditional_type(target));
            self.infer_from_types(n, a, b);
        } else {
            let targets = [self.true_type_from_conditional_type(target), self.false_type_from_conditional_type(target)];
            let save = n.priority;
            n.priority |= if n.contravariant { P_CONTRAVARIANT_CONDITIONAL } else { 0 };
            let tf = self.flags(target);
            self.infer_to_multiple_types(n, source, &targets, tf);
            n.priority = save;
        }
    }

    /// `inferToTemplateLiteralType`.
    fn infer_to_template_literal_type(&mut self, n: &mut State, source: TypeId, target: TypeId) {
        let TypeData::TemplateLiteral { texts, types } = self.ty(target).data.clone() else { return };
        let matches = self.infer_types_from_template_literal_type(source, target);
        if matches.is_none() && !texts.iter().all(String::is_empty) {
            return;
        }
        for (i, &t) in types.iter().enumerate() {
            let s = match &matches {
                Some(m) => m[i],
                None => self.never,
            };
            if let TypeData::Literal { value: Literal::Str(text), .. } = self.ty(s).data.clone()
                && self.flags(t).intersects(TypeFlags::TYPE_VARIABLE)
                && let Some(info) = self.inference_info_for_type(n, t)
                && let Some(constraint) = self.base_constraint_of_type(self.info(info).type_parameter)
                && !self.flags(constraint).intersects(TypeFlags::ANY)
            {
                let parts = self.distributed(constraint);
                let mut all = TypeFlags::NONE;
                for p in &parts {
                    all |= self.flags(*p);
                }
                if !all.intersects(TypeFlags::STRING) {
                    if all.intersects(TypeFlags::NUMBER_LIKE) && !crate::jsnum::is_valid_number_string(&text, true) {
                        all = all.without(TypeFlags::NUMBER_LIKE);
                    }
                    if all.intersects(TypeFlags::BIG_INT_LIKE) && !crate::jsnum::is_valid_big_int_string(&text, true) {
                        all = all.without(TypeFlags::BIG_INT_LIKE);
                    }
                    let mut matching = self.never;
                    for p in parts {
                        matching = self.choose_template_placeholder(matching, p, s, &text, all);
                    }
                    if !self.flags(matching).intersects(TypeFlags::NEVER) {
                        self.infer_from_types(n, matching, t);
                        continue;
                    }
                }
            }
            self.infer_from_types(n, s, t);
        }
    }

    /// The `choose` of `inferToTemplateLiteralType`: which constituent of a
    /// constraint a string literal is read as.
    fn choose_template_placeholder(&mut self, left: TypeId, right: TypeId, source: TypeId, text: &str, all: TypeFlags) -> TypeId {
        let (lf, rf) = (self.flags(left), self.flags(right));
        let num = |c: &mut Self| c.get_literal_type(Literal::num(crate::jsnum::string_to_number(text)));
        if !rf.intersects(all) {
            return left;
        }
        if lf.intersects(TypeFlags::STRING) {
            return left;
        }
        if rf.intersects(TypeFlags::STRING) {
            return source;
        }
        if lf.intersects(TypeFlags::TEMPLATE_LITERAL) {
            return left;
        }
        if rf.intersects(TypeFlags::TEMPLATE_LITERAL)
            && self.is_type_matched_by_template_literal_type(source, right, &mut |c: &mut Self, a, b| {
                if c.is_type_assignable_to(a, b) { crate::relater::TRUE } else { crate::relater::FALSE }
            })
        {
            return source;
        }
        if lf.intersects(TypeFlags::STRING_MAPPING) {
            return left;
        }
        if let TypeData::StringMapping { symbol, .. } = self.ty(right).data {
            let mapped = self.get_string_mapping_type(symbol, source);
            if mapped == source {
                return source;
            }
        }
        if lf.intersects(TypeFlags::STRING_LITERAL) {
            return left;
        }
        if matches!(&self.ty(right).data, TypeData::Literal { value: Literal::Str(v), .. } if v == text) {
            return right;
        }
        if lf.intersects(TypeFlags::NUMBER) {
            return left;
        }
        if rf.intersects(TypeFlags::NUMBER) {
            return num(self);
        }
        if lf.intersects(TypeFlags::ENUM) {
            return left;
        }
        if rf.intersects(TypeFlags::ENUM) {
            return num(self);
        }
        if lf.intersects(TypeFlags::NUMBER_LITERAL) {
            return left;
        }
        if let TypeData::Literal { value: Literal::Num(bits), .. } = self.ty(right).data
            && f64::from_bits(bits) == crate::jsnum::string_to_number(text)
        {
            return right;
        }
        if lf.intersects(TypeFlags::BIG_INT) {
            return left;
        }
        if rf.intersects(TypeFlags::BIG_INT) {
            return self.get_literal_type(Literal::BigInt(text.to_string()));
        }
        if lf.intersects(TypeFlags::BIG_INT_LITERAL) {
            return left;
        }
        if matches!(&self.ty(right).data, TypeData::Literal { value: Literal::BigInt(v), .. } if v == text) {
            return right;
        }
        if lf.intersects(TypeFlags::BOOLEAN) {
            return left;
        }
        if rf.intersects(TypeFlags::BOOLEAN) {
            return match text {
                "true" => self.true_,
                "false" => self.false_,
                _ => self.boolean,
            };
        }
        if lf.intersects(TypeFlags::BOOLEAN_LITERAL) {
            return left;
        }
        if matches!(&self.ty(right).data, TypeData::Literal { value: Literal::Bool(b), .. } if (if *b { "true" } else { "false" }) == text) {
            return right;
        }
        if lf.intersects(TypeFlags::UNDEFINED) {
            return left;
        }
        if rf.intersects(TypeFlags::UNDEFINED) && text == "undefined" {
            return right;
        }
        if lf.intersects(TypeFlags::NULL) {
            return left;
        }
        if rf.intersects(TypeFlags::NULL) && text == "null" {
            return right;
        }
        left
    }

    /// `inferFromGenericMappedTypes`.
    fn infer_from_generic_mapped_types(&mut self, n: &mut State, source: TypeId, target: TypeId) {
        let (sc, tc) = (self.constraint_type_from_mapped_type(source), self.constraint_type_from_mapped_type(target));
        self.infer_from_types(n, sc, tc);
        let (st, tt) = (self.template_type_from_mapped_type(source), self.template_type_from_mapped_type(target));
        self.infer_from_types(n, st, tt);
        if let (Some(sn), Some(tn)) = (self.name_type_from_mapped_type(source), self.name_type_from_mapped_type(target)) {
            self.infer_from_types(n, sn, tn);
        }
    }

    /// `inferFromObjectTypes`.
    fn infer_from_object_types(&mut self, n: &mut State, source: TypeId, target: TypeId) {
        if let (Some(st), Some(tt)) = (self.reference_target(source), self.reference_target(target))
            && (st == tt || (self.is_array_type(source) && self.is_array_type(target)))
        {
            let (sa, ta) = (self.type_arguments(source), self.type_arguments(target));
            let variances = self.get_variances(st);
            self.infer_from_type_arguments(n, &sa, &ta, &variances);
            return;
        }
        if self.is_generic_mapped_type(source) && self.is_generic_mapped_type(target) {
            self.infer_from_generic_mapped_types(n, source, target);
        }
        if self.object_flags(target).intersects(ObjectFlags::MAPPED) && self.name_type_from_mapped_type(target).is_none() {
            let constraint = self.constraint_type_from_mapped_type(target);
            if self.infer_to_mapped_type(n, source, target, constraint) {
                return;
            }
        }
        if self.types_definitely_unrelated(source, target) {
            return;
        }
        if self.is_array_or_tuple_type(source) {
            if self.is_tuple_type(target) {
                self.infer_to_tuple_type(n, source, target);
                return;
            }
            if self.is_array_type(target) {
                self.infer_from_index_types(n, source, target);
                return;
            }
        }
        self.infer_from_properties(n, source, target);
        self.infer_from_signatures(n, source, target, false);
        self.infer_from_signatures(n, source, target, true);
        self.infer_from_index_types(n, source, target);
    }

    /// The tuple arm of `inferFromObjectTypes`.
    fn infer_to_tuple_type(&mut self, n: &mut State, source: TypeId, target: TypeId) {
        let source_arity = self.type_reference_arity(source);
        let target_arity = self.type_reference_arity(target);
        let elements = self.type_arguments(target);
        let ti = self.tuple_info(target).expect("a tuple");
        let infos = ti.element_flags.clone();
        let sa = self.type_arguments(source);
        let si = self.tuple_info(source);
        if si.is_some() && self.is_tuple_type_structure_matching(source, target) {
            for i in 0..target_arity {
                self.infer_from_types(n, sa[i], elements[i]);
            }
            return;
        }
        let mut start = 0;
        let mut end = 0;
        if let Some(si) = &si {
            start = si.fixed_length.min(ti.fixed_length);
            if ti.combined_flags.intersects(ElementFlags::VARIABLE) {
                end = end_element_count(si, ElementFlags::FIXED).min(end_element_count(&ti, ElementFlags::FIXED));
            }
        }
        for i in 0..start {
            self.infer_from_types(n, sa[i], elements[i]);
        }
        let single_rest = match &si {
            None => true,
            Some(si) => source_arity - start - end == 1 && si.element_flags[start].intersects(ElementFlags::REST),
        };
        if single_rest {
            let rest = sa[start];
            for i in start..target_arity - end {
                let t = if infos[i].intersects(ElementFlags::VARIADIC) { self.create_array_type(rest, false) } else { rest };
                self.infer_from_types(n, t, elements[i]);
            }
        } else {
            let middle = target_arity - start - end;
            if middle == 2 {
                if (infos[start] & infos[start + 1]).intersects(ElementFlags::VARIADIC) {
                    if let Some(info) = self.inference_info_for_type(n, elements[start])
                        && let Some(arity) = self.info(info).implied_arity
                    {
                        let a = self.slice_tuple_type(source, start, (end + source_arity) as isize - arity as isize);
                        self.infer_from_types(n, a, elements[start]);
                        let b = self.slice_tuple_type(source, start + arity, end as isize);
                        self.infer_from_types(n, b, elements[start + 1]);
                    }
                } else if infos[start].intersects(ElementFlags::VARIADIC) && infos[start + 1].intersects(ElementFlags::REST) {
                    if let Some(info) = self.inference_info_for_type(n, elements[start])
                        && let Some(constraint) = self.base_constraint_of_type(self.info(info).type_parameter)
                        && let Some(ci) = self.tuple_info(constraint)
                        && !ci.combined_flags.intersects(ElementFlags::VARIABLE)
                    {
                        let implied = ci.fixed_length;
                        let a = self.slice_tuple_type(source, start, source_arity as isize - (start + implied) as isize);
                        self.infer_from_types(n, a, elements[start]);
                        if let Some(rest) = self.element_type_of_slice_of_tuple_type(source, start + implied, end, false, false) {
                            self.infer_from_types(n, rest, elements[start + 1]);
                        }
                    }
                } else if infos[start].intersects(ElementFlags::REST)
                    && infos[start + 1].intersects(ElementFlags::VARIADIC)
                    && let Some(info) = self.inference_info_for_type(n, elements[start + 1])
                    && let Some(constraint) = self.base_constraint_of_type(self.info(info).type_parameter)
                    && let Some(ci) = self.tuple_info(constraint)
                    && !ci.combined_flags.intersects(ElementFlags::VARIABLE)
                {
                    let implied = ci.fixed_length;
                    let end_index = source_arity - end_element_count(&ti, ElementFlags::FIXED);
                    if end_index >= implied && end_index - implied >= start {
                        let start_index = end_index - implied;
                        let flags = si.as_ref().map(|s| s.element_flags[start_index..end_index].to_vec()).unwrap_or_default();
                        let trailing = self.create_tuple_type(sa[start_index..end_index].to_vec(), flags, false, Vec::new());
                        if let Some(rest) = self.element_type_of_slice_of_tuple_type(source, start, end + implied, false, false) {
                            self.infer_from_types(n, rest, elements[start]);
                        }
                        self.infer_from_types(n, trailing, elements[start + 1]);
                    }
                }
            } else if middle == 1 && infos[start].intersects(ElementFlags::VARIADIC) {
                let p = if infos[target_arity - 1].intersects(ElementFlags::OPTIONAL) { P_SPECULATIVE_TUPLE } else { P_NONE };
                let slice = self.slice_tuple_type(source, start, end as isize);
                self.infer_with_priority(n, slice, elements[start], p);
            } else if middle == 1
                && infos[start].intersects(ElementFlags::REST)
                && let Some(rest) = self.element_type_of_slice_of_tuple_type(source, start, end, false, false)
            {
                self.infer_from_types(n, rest, elements[start]);
            }
        }
        for i in 0..end {
            self.infer_from_types(n, sa[source_arity - i - 1], elements[target_arity - i - 1]);
        }
    }

    /// `inferFromProperties`.
    fn infer_from_properties(&mut self, n: &mut State, source: TypeId, target: TypeId) {
        for tp in self.get_properties_of_object_type(target) {
            let name = self.symbols.get(tp).name.clone();
            if let Some(sp) = self.get_property_of_type(source, &name) {
                let (s, t) = (self.get_type_of_symbol(sp), self.get_type_of_symbol(tp));
                self.infer_from_types(n, s, t);
            }
        }
    }

    /// `inferFromSignatures`: bottom up, the first source signature taking
    /// any excess target ones.
    fn infer_from_signatures(&mut self, n: &mut State, source: TypeId, target: TypeId, construct: bool) {
        let ss = self.get_signatures_of_type(source, construct);
        if ss.is_empty() {
            return;
        }
        let ts = self.get_signatures_of_type(target, construct);
        let (sl, tl) = (ss.len(), ts.len());
        for (i, t) in ts.iter().enumerate() {
            let si = (sl + i).saturating_sub(tl);
            let s = self.get_base_signature(ss[si]);
            let t = self.erased_signature(*t);
            self.infer_from_signature(n, s, t);
        }
    }

    /// `inferFromSignature`.
    fn infer_from_signature(&mut self, n: &mut State, source: SignatureId, target: SignatureId) {
        let save = n.bivariant;
        let method_like = self.signature(target).declaration.is_some_and(|d| match self.kind(d) {
            oxc_ast::AstKind::MethodDefinition(_) | oxc_ast::AstKind::TSMethodSignature(_) => true,
            oxc_ast::AstKind::Function(_) => matches!(self.sem(d.file).nodes().parent_kind(d.node), oxc_ast::AstKind::MethodDefinition(_)),
            _ => false,
        });
        n.bivariant = n.bivariant || method_like;
        for (s, t) in self.parameter_type_pairs(source, target) {
            self.infer_from_contravariant_types(n, s, t);
        }
        n.bivariant = save;
        for (s, t) in self.return_type_pairs(source, target) {
            self.infer_from_types(n, s, t);
        }
    }

    /// `applyToReturnTypes`, collected.
    pub(crate) fn return_type_pairs(&mut self, source: SignatureId, target: SignatureId) -> Vec<(TypeId, TypeId)> {
        if let Some(tp) = self.get_type_predicate_of_signature(target)
            && let Some(sp) = self.get_type_predicate_of_signature(source)
            && type_predicate_kinds_match(&sp, &tp)
            && let (Some(st), Some(tt)) = (sp.ty, tp.ty)
        {
            return vec![(st, tt)];
        }
        let tr = self.return_type_of_signature(target);
        if self.could_contain_type_variables(tr) {
            let sr = self.return_type_of_signature(source);
            return vec![(sr, tr)];
        }
        Vec::new()
    }

    /// `inferFromIndexTypes`.
    fn infer_from_index_types(&mut self, n: &mut State, source: TypeId, target: TypeId) {
        let priority = if (self.object_flags(source) & self.object_flags(target)).intersects(ObjectFlags::MAPPED) { P_HOMOMORPHIC_MAPPED_TYPE } else { P_NONE };
        let infos = self.index_infos_of_type(target);
        if self.is_object_type_with_inferable_index(source) {
            for ti in &infos {
                let mut prop_types = Vec::new();
                for p in self.get_properties_of_type(source) {
                    let key = self.literal_type_from_property(p, TypeFlags::STRING_OR_NUMBER_LITERAL | TypeFlags::UNIQUE_ES_SYMBOL);
                    if self.is_applicable_index_type(key, ti.key) {
                        let mut pt = self.get_type_of_symbol(p);
                        if self.symbols.get(p).flags.intersects(SymbolFlags::OPTIONAL) {
                            pt = self.remove_undefined(pt);
                        }
                        prop_types.push(pt);
                    }
                }
                for si in self.index_infos_of_type(source) {
                    if self.is_applicable_index_type(si.key, ti.key) {
                        prop_types.push(si.value);
                    }
                }
                if !prop_types.is_empty() {
                    let u = self.get_union_type(&prop_types);
                    self.infer_with_priority(n, u, ti.value, priority);
                }
            }
        }
        for ti in &infos {
            if let Some(si) = self.get_applicable_index_info(source, ti.key) {
                self.infer_with_priority(n, si.value, ti.value, priority);
            }
        }
    }

    /// `inferToMappedType`.
    fn infer_to_mapped_type(&mut self, n: &mut State, source: TypeId, target: TypeId, constraint: TypeId) -> bool {
        let cf = self.flags(constraint);
        if cf.intersects(TypeFlags::UNION_OR_INTERSECTION) {
            let mut result = false;
            for t in self.ty(constraint).types().to_vec() {
                result = self.infer_to_mapped_type(n, source, target, t) || result;
            }
            return result;
        }
        if let TypeData::Index { target: it } = self.ty(constraint).data {
            if let Some(info) = self.inference_info_for_type(n, it)
                && !self.info(info).is_fixed
                && let Some(inferred) = self.infer_type_for_homomorphic_mapped_type(source, target, constraint)
            {
                let p = if self.object_flags(source).intersects(ObjectFlags::NON_INFERRABLE_TYPE) {
                    P_PARTIAL_HOMOMORPHIC_MAPPED_TYPE
                } else {
                    P_HOMOMORPHIC_MAPPED_TYPE
                };
                let tp = self.info(info).type_parameter;
                self.infer_with_priority(n, inferred, tp, p);
            }
            return true;
        }
        if cf.intersects(TypeFlags::TYPE_PARAMETER) {
            let keys = self.get_index_type(source);
            self.infer_with_priority(n, keys, constraint, P_MAPPED_TYPE_CONSTRAINT);
            if let Some(extended) = self.constraint_of_type(constraint)
                && self.infer_to_mapped_type(n, source, target, extended)
            {
                return true;
            }
            let mut parts: Vec<TypeId> = self.get_properties_of_type(source).into_iter().map(|p| self.get_type_of_symbol(p)).collect();
            for i in self.index_infos_of_type(source) {
                parts.push(i.value);
            }
            let u = self.get_union_type(&parts);
            let template = self.template_type_from_mapped_type(target);
            self.infer_from_types(n, u, template);
            return true;
        }
        false
    }

    /// `inferTypeForHomomorphicMappedType`.
    fn infer_type_for_homomorphic_mapped_type(&mut self, source: TypeId, target: TypeId, constraint: TypeId) -> Option<TypeId> {
        let key = (source, target, constraint);
        if let Some(t) = self.inference.reverse_homomorphic.get(&key) {
            return *t;
        }
        let t = self.create_reverse_mapped_type(source, target, constraint);
        self.inference.reverse_homomorphic.insert(key, t);
        t
    }

    /// `createReverseMappedType`.
    fn create_reverse_mapped_type(&mut self, source: TypeId, target: TypeId, constraint: TypeId) -> Option<TypeId> {
        let has_string_index = self.get_index_info_of_type(source, self.string).is_some();
        if !(has_string_index || (!self.get_properties_of_type(source).is_empty() && self.is_partially_inferable_type(source))) {
            return None;
        }
        if self.is_array_type(source) {
            let e = self.type_arguments(source)[0];
            let element = self.infer_reverse_mapped_type(e, target, constraint)?;
            let readonly = self.is_readonly_array_type(source);
            return Some(self.create_array_type(element, readonly));
        }
        if let Some(si) = self.tuple_info(source) {
            let mut elements = Vec::new();
            for e in self.element_types(source) {
                elements.push(self.infer_reverse_mapped_type(e, target, constraint)?);
            }
            let flags: Vec<ElementFlags> = if self.mapped_type_modifiers(target) & crate::mapped::INCLUDE_OPTIONAL != 0 {
                si.element_flags.iter().map(|f| if f.intersects(ElementFlags::OPTIONAL) { ElementFlags::REQUIRED } else { *f }).collect()
            } else {
                si.element_flags.clone()
            };
            return Some(self.create_tuple_type(elements, flags, si.readonly, Vec::new()));
        }
        let mut t = Type::new(TypeFlags::OBJECT, TypeData::Object(ObjectKind::ReverseMapped { source, mapped: target, constraint }));
        t.object_flags = ObjectFlags::REVERSE_MAPPED | ObjectFlags::ANONYMOUS;
        Some(self.add(t))
    }

    /// `isPartiallyInferableType`.
    fn is_partially_inferable_type(&mut self, t: TypeId) -> bool {
        if !self.object_flags(t).intersects(ObjectFlags::NON_INFERRABLE_TYPE) {
            return true;
        }
        if self.object_flags(t).intersects(ObjectFlags::OBJECT_LITERAL) {
            for p in self.get_properties_of_type(t) {
                let pt = self.get_type_of_symbol(p);
                if self.is_partially_inferable_type(pt) {
                    return true;
                }
            }
        }
        if self.is_tuple_type(t) {
            for e in self.element_types(t) {
                if self.is_partially_inferable_type(e) {
                    return true;
                }
            }
        }
        false
    }

    /// `inferReverseMappedType`.
    pub(crate) fn infer_reverse_mapped_type(&mut self, source: TypeId, target: TypeId, constraint: TypeId) -> Option<TypeId> {
        let key = (source, target, constraint);
        if let Some(t) = self.inference.reverse_mapped.get(&key) {
            return Some(t.unwrap_or(self.unknown));
        }
        self.inference.reverse_source_stack.push(source);
        self.inference.reverse_target_stack.push(target);
        let save = self.inference.reverse_expanding;
        let (ss, ts) = (self.inference.reverse_source_stack.clone(), self.inference.reverse_target_stack.clone());
        if self.is_deeply_nested_type(source, &ss, 2) {
            self.inference.reverse_expanding |= 1;
        }
        if self.is_deeply_nested_type(target, &ts, 2) {
            self.inference.reverse_expanding |= 2;
        }
        let t = if self.inference.reverse_expanding != 3 { Some(self.infer_reverse_mapped_type_worker(source, target, constraint)) } else { None };
        self.inference.reverse_source_stack.pop();
        self.inference.reverse_target_stack.pop();
        self.inference.reverse_expanding = save;
        self.inference.reverse_mapped.insert(key, t);
        t
    }

    fn infer_reverse_mapped_type_worker(&mut self, source: TypeId, target: TypeId, constraint: TypeId) -> TypeId {
        let TypeData::Index { target: ct } = self.ty(constraint).data else { return self.unknown };
        let tp = self.type_parameter_from_mapped_type(target);
        let type_parameter = self.get_indexed_access_type(ct, tp);
        let template = self.template_type_from_mapped_type(target);
        let info = self.new_info(InferenceInfo::new(type_parameter));
        self.infer_types_into(None, vec![info], source, template, P_NONE, false);
        let t = self.type_from_inference(info).unwrap_or(self.unknown);
        self.get_widened_type(t)
    }

    /// `resolveReverseMappedTypeMembers`.
    pub(crate) fn resolve_reverse_mapped_type_members(&mut self, t: TypeId) -> Resolved {
        let TypeData::Object(ObjectKind::ReverseMapped { source, mapped, constraint }) = self.ty(t).data else { return Resolved::default() };
        let index_info = self.get_index_info_of_type(source, self.string);
        let modifiers = self.mapped_type_modifiers(mapped);
        let readonly_mask = modifiers & crate::mapped::INCLUDE_READONLY == 0;
        let optional_mask = if modifiers & crate::mapped::INCLUDE_OPTIONAL != 0 { SymbolFlags::NONE } else { SymbolFlags::OPTIONAL };
        let mut index_infos = Vec::new();
        if let Some(info) = index_info {
            let value = self.infer_reverse_mapped_type(info.value, mapped, constraint).unwrap_or(self.unknown);
            index_infos.push(IndexInfo { key: self.string, value, readonly: readonly_mask && info.readonly, declaration: None });
        }
        let limited = self.limited_constraint(mapped, constraint);
        let mut properties = Vec::new();
        for p in self.get_properties_of_type(source) {
            if let Some(l) = limited {
                let name = self.literal_type_from_property(p, TypeFlags::STRING_OR_NUMBER_LITERAL | TypeFlags::UNIQUE_ES_SYMBOL);
                if !self.is_type_assignable_to(name, l) {
                    continue;
                }
            }
            let original = self.symbols.get(p).clone();
            let mut check_flags = CheckFlags::REVERSE_MAPPED;
            if readonly_mask && self.is_readonly_symbol(p) {
                check_flags |= CheckFlags::READONLY;
            }
            let mut s = Symbol::new(SymbolFlags::PROPERTY | (original.flags & optional_mask), original.name.clone());
            s.check_flags = check_flags;
            s.declarations = original.declarations.clone();
            let id = self.symbols.add(s);
            let name_type = self.links.get(&p).and_then(|l| l.name_type);
            let property_type = self.get_type_of_symbol(p);
            let TypeData::Index { target: ct } = self.ty(constraint).data else { continue };
            let (links_mapped, links_constraint) = match self.ty(ct).data {
                TypeData::IndexedAccess { object, index, .. }
                    if self.flags(object).intersects(TypeFlags::TYPE_PARAMETER) && self.flags(index).intersects(TypeFlags::TYPE_PARAMETER) =>
                {
                    let replaced = self.replace_indexed_access(mapped, ct, object);
                    let keys = self.get_index_type(object);
                    (replaced, keys)
                }
                _ => (mapped, constraint),
            };
            let l = self.links(id);
            l.name_type = name_type;
            l.reverse_mapped = Some((property_type, links_mapped, links_constraint));
            properties.push(id);
        }
        Resolved::from_properties(properties, Vec::new(), Vec::new(), index_infos, &self.symbols)
    }

    /// `getTypeOfReverseMappedSymbol`.
    pub(crate) fn type_of_reverse_mapped_symbol(&mut self, s: SymbolId) -> TypeId {
        let Some((property, mapped, constraint)) = self.links.get(&s).and_then(|l| l.reverse_mapped) else { return self.unknown };
        self.infer_reverse_mapped_type(property, mapped, constraint).unwrap_or(self.unknown)
    }

    /// `getLimitedConstraint`.
    fn limited_constraint(&mut self, mapped: TypeId, constraint: TypeId) -> Option<TypeId> {
        let c = self.constraint_type_from_mapped_type(mapped);
        if !self.flags(c).intersects(TypeFlags::UNION_OR_INTERSECTION) {
            return None;
        }
        let origin = match self.ty(c).data {
            TypeData::Union { origin, .. } => origin?,
            _ => c,
        };
        if !self.flags(origin).intersects(TypeFlags::INTERSECTION) {
            return None;
        }
        let kept: Vec<TypeId> = self.ty(origin).types().iter().copied().filter(|t| *t != constraint).collect();
        let l = self.get_intersection_type(&kept, None);
        if l != self.never { Some(l) } else { None }
    }

    /// `replaceIndexedAccess`.
    fn replace_indexed_access(&mut self, instantiable: TypeId, t: TypeId, replacement: TypeId) -> TypeId {
        let TypeData::IndexedAccess { object, index, .. } = self.ty(t).data else { return instantiable };
        let zero = self.get_literal_type(Literal::num(0.0));
        let tuple = self.create_tuple_type(vec![replacement], vec![ElementFlags::REQUIRED], false, Vec::new());
        let m = self.mapper(Mapper::Array { sources: vec![index, object], targets: vec![zero, tuple] });
        self.instantiate_type(instantiable, Some(m))
    }

    /// `typesDefinitelyUnrelated`.
    fn types_definitely_unrelated(&mut self, source: TypeId, target: TypeId) -> bool {
        if let (Some(s), Some(t)) = (self.tuple_info(source), self.tuple_info(target)) {
            return (!t.combined_flags.intersects(ElementFlags::VARIADIC) && t.min_length > s.min_length)
                || (!t.combined_flags.intersects(ElementFlags::VARIABLE)
                    && (s.combined_flags.intersects(ElementFlags::VARIABLE) || t.fixed_length < s.fixed_length));
        }
        self.get_unmatched_property_ex(source, target, false, true).is_some() && self.get_unmatched_property_ex(target, source, false, false).is_some()
    }

    /// `isTupleTypeStructureMatching`.
    fn is_tuple_type_structure_matching(&self, a: TypeId, b: TypeId) -> bool {
        if self.type_reference_arity(a) != self.type_reference_arity(b) {
            return false;
        }
        let (Some(x), Some(y)) = (self.tuple_info(a), self.tuple_info(b)) else { return false };
        x.element_flags.iter().zip(&y.element_flags).all(|(p, q)| (*p & ElementFlags::VARIABLE) == (*q & ElementFlags::VARIABLE))
    }

    /// `isTypeOrBaseIdenticalTo`.
    fn is_type_or_base_identical_to(&mut self, s: TypeId, t: TypeId) -> bool {
        self.is_type_identical_to(s, t)
            || (self.flags(t).intersects(TypeFlags::STRING) && self.flags(s).intersects(TypeFlags::STRING_LITERAL))
            || (self.flags(t).intersects(TypeFlags::NUMBER) && self.flags(s).intersects(TypeFlags::NUMBER_LITERAL))
    }

    /// `isTypeCloselyMatchedBy`.
    fn is_type_closely_matched_by(&mut self, s: TypeId, t: TypeId) -> bool {
        let (a, b) = (self.ty(s), self.ty(t));
        (a.flags.intersects(TypeFlags::OBJECT) && b.flags.intersects(TypeFlags::OBJECT) && a.symbol.is_some() && a.symbol == b.symbol)
            || matches!((&a.alias, &b.alias), (Some(x), Some(y)) if !x.args.is_empty() && x.symbol == y.symbol)
    }

    /// `createEmptyObjectTypeFromStringLiteral`: an object with a property
    /// of type `any` per string literal.
    fn create_empty_object_type_from_string_literal(&mut self, t: TypeId) -> TypeId {
        let mut properties = Vec::new();
        for part in self.distributed(t) {
            let TypeData::Literal { value: Literal::Str(name), .. } = self.ty(part).data.clone() else { continue };
            let mut s = Symbol::new(SymbolFlags::PROPERTY, name);
            if let Some(sym) = self.ty(part).symbol {
                s.declarations = self.symbols.get(sym).declarations.clone();
                s.value_declaration = self.symbols.get(sym).value_declaration;
            }
            let id = self.symbols.add(s);
            self.links(id).ty = Some(self.any);
            properties.push(id);
        }
        let index_infos = if self.flags(t).intersects(TypeFlags::STRING) {
            vec![IndexInfo { key: self.string, value: self.empty_object, readonly: false, declaration: None }]
        } else {
            Vec::new()
        };
        let result = self.create_anonymous_type(None, None);
        self.resolved.insert(result, Rc::new(Resolved::from_properties(properties, Vec::new(), Vec::new(), index_infos, &self.symbols)));
        result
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

    /// `isTypeParameterAtTopLevel`.
    fn is_type_parameter_at_top_level(&mut self, t: TypeId, tp: TypeId, depth: u32) -> bool {
        if t == tp {
            return true;
        }
        if self.flags(t).intersects(TypeFlags::UNION_OR_INTERSECTION) {
            return self.ty(t).types().to_vec().into_iter().any(|m| self.is_type_parameter_at_top_level(m, tp, depth));
        }
        if depth < 3 && self.flags(t).intersects(TypeFlags::CONDITIONAL) {
            let a = self.true_type_from_conditional_type(t);
            if self.is_type_parameter_at_top_level(a, tp, depth + 1) {
                return true;
            }
            let b = self.false_type_from_conditional_type(t);
            return self.is_type_parameter_at_top_level(b, tp, depth + 1);
        }
        false
    }

    /// `isTypeParameterAtTopLevelInReturnType`.
    fn is_type_parameter_at_top_level_in_return_type(&mut self, s: SignatureId, tp: TypeId) -> bool {
        if let Some(p) = self.get_type_predicate_of_signature(s) {
            return p.ty.is_some_and(|t| self.is_type_parameter_at_top_level(t, tp, 0));
        }
        let r = self.return_type_of_signature(s);
        self.is_type_parameter_at_top_level(r, tp, 0)
    }

    // ------------------------------------------------------ inferred types

    /// `getInferredTypes`.
    pub(crate) fn get_inferred_types(&mut self, ctx: InferenceContextId) -> Vec<TypeId> {
        let n = self.inference_context(ctx).inferences.len();
        (0..n).map(|i| self.get_inferred_type(ctx, i)).collect()
    }

    fn compare_for_context(&mut self, ctx: InferenceContextId, s: TypeId, t: TypeId) -> bool {
        let relation = self.inference_context(ctx).compare.unwrap_or(Relation::Assignable);
        self.is_type_related_to(s, t, relation)
    }

    /// `getInferredType`.
    pub(crate) fn get_inferred_type(&mut self, ctx: InferenceContextId, index: usize) -> TypeId {
        let c = self.inference_context(ctx).clone();
        let id = c.inferences[index];
        if let Some(t) = self.info(id).inferred {
            return t;
        }
        let info = self.info(id).clone();
        if info.type_parameter == self.error {
            return info.type_parameter;
        }
        let mut inferred = None;
        let mut fallback = None;
        if let Some(sig) = c.signature {
            let covariant = if info.candidates.is_empty() { None } else { Some(self.covariant_inference(&info, sig)) };
            let contravariant = if info.contra_candidates.is_empty() { None } else { Some(self.contravariant_inference(&info)) };
            if covariant.is_some() || contravariant.is_some() {
                let prefer_covariant = match (covariant, contravariant) {
                    (Some(_), None) => true,
                    (Some(cv), Some(_)) => {
                        !self.flags(cv).intersects(TypeFlags::NEVER | TypeFlags::ANY)
                            && info.contra_candidates.iter().any(|t| self.is_type_assignable_to(cv, *t))
                            && c.inferences.iter().all(|other| {
                                let o = self.info(*other).clone();
                                (*other != id && self.constraint_of_type_parameter(o.type_parameter) != Some(info.type_parameter))
                                    || o.candidates.iter().all(|t| self.is_type_assignable_to(*t, cv))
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
            } else if c.flags & IF_NO_DEFAULT != 0 {
                inferred = Some(self.silent_never);
            } else if let Some(d) = self.default_of_type_parameter(info.type_parameter) {
                let back = self.backreference_mapper(ctx, index);
                let m = self.mapper(Mapper::Merged(back, c.non_fixing_mapper));
                inferred = Some(self.instantiate_type(d, Some(m)));
            }
        } else {
            inferred = self.type_from_inference(id);
        }
        let default = if c.flags & IF_ANY_DEFAULT != 0 { self.any } else { self.unknown };
        self.info_mut(id).inferred = Some(inferred.unwrap_or(default));
        if let Some(constraint) = self.constraint_of_type_parameter(info.type_parameter) {
            let instantiated = self.instantiate_type(constraint, Some(c.non_fixing_mapper));
            if let Some(t) = inferred {
                let with_this = self.get_type_with_this_argument(instantiated, Some(t));
                if !self.compare_for_context(ctx, t, with_this) {
                    let filtered = if info.priority == P_RETURN_TYPE {
                        Some(self.map_type(t, |ch, x| if ch.compare_for_context(ctx, x, with_this) { x } else { ch.never }))
                    } else {
                        None
                    };
                    inferred = filtered.filter(|f| !self.flags(*f).intersects(TypeFlags::NEVER));
                }
            }
            if inferred.is_none() {
                inferred = Some(match fallback {
                    Some(f) => {
                        let with_this = self.get_type_with_this_argument(instantiated, Some(f));
                        if self.compare_for_context(ctx, f, with_this) { f } else { instantiated }
                    }
                    None => instantiated,
                });
            }
            self.info_mut(id).inferred = inferred;
        }
        for cache in &mut self.active_mapper_caches {
            cache.clear();
        }
        self.info(id).inferred.expect("set above")
    }

    /// `getCovariantInference`.
    fn covariant_inference(&mut self, info: &InferenceInfo, sig: SignatureId) -> TypeId {
        let candidates = self.union_object_and_array_literal_candidates(&info.candidates);
        let primitive_constraint = self.has_primitive_constraint(info.type_parameter) || self.is_const_type_variable(info.type_parameter, 0);
        let widen = !primitive_constraint && info.top_level && (info.is_fixed || !self.is_type_parameter_at_top_level_in_return_type(sig, info.type_parameter));
        let base: Vec<TypeId> = if primitive_constraint {
            candidates.iter().map(|c| self.get_regular_type(*c)).collect()
        } else if widen {
            candidates.iter().map(|c| self.get_widened_literal_type(*c)).collect()
        } else {
            candidates
        };
        let unwidened = if info.priority & P_IMPLIES_COMBINATION != 0 {
            self.get_union_type_ex(&base, UnionReduction::Subtype, None, None)
        } else {
            self.get_common_supertype(&base)
        };
        self.get_widened_type(unwidened)
    }

    /// `getContravariantInference`.
    fn contravariant_inference(&mut self, info: &InferenceInfo) -> TypeId {
        if info.priority & P_IMPLIES_COMBINATION != 0 {
            return self.get_intersection_type(&info.contra_candidates, None);
        }
        self.get_common_subtype(&info.contra_candidates)
    }

    /// `unionObjectAndArrayLiteralCandidates`.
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

    /// `hasPrimitiveConstraint`.
    fn has_primitive_constraint(&mut self, tp: TypeId) -> bool {
        match self.constraint_of_type_parameter(tp) {
            Some(c) => {
                let c = if self.flags(c).intersects(TypeFlags::CONDITIONAL) { self.default_constraint_of_conditional_type(c) } else { c };
                self.maybe_type_of_kind(c, TypeFlags::PRIMITIVE | TypeFlags::INDEX | TypeFlags::TEMPLATE_LITERAL | TypeFlags::STRING_MAPPING)
            }
            None => false,
        }
    }

    /// `isConstTypeVariable`.
    pub(crate) fn is_const_type_variable(&mut self, t: TypeId, depth: u32) -> bool {
        if depth >= 5 {
            return false;
        }
        let f = self.flags(t);
        if f.intersects(TypeFlags::TYPE_PARAMETER) {
            let Some(s) = self.ty(t).symbol else { return false };
            return self.symbols.get(s).declarations.iter().any(|d| matches!(self.kind(*d), oxc_ast::AstKind::TSTypeParameter(p) if p.r#const));
        }
        if f.intersects(TypeFlags::UNION_OR_INTERSECTION) {
            return self.ty(t).types().to_vec().into_iter().any(|m| self.is_const_type_variable(m, depth));
        }
        match self.ty(t).data {
            TypeData::IndexedAccess { object, .. } => return self.is_const_type_variable(object, depth + 1),
            TypeData::Conditional { .. } => {
                return match self.constraint_of_conditional_type(t) {
                    Some(c) => self.is_const_type_variable(c, depth + 1),
                    None => false,
                };
            }
            TypeData::Substitution { base, .. } => return self.is_const_type_variable(base, depth),
            _ => {}
        }
        if self.object_flags(t).intersects(ObjectFlags::MAPPED) {
            return self.homomorphic_type_variable_of(t).is_some_and(|v| self.is_const_type_variable(v, depth));
        }
        if self.is_generic_tuple_type(t) {
            let info = self.tuple_info(t).expect("a tuple");
            for (i, e) in self.element_types(t).into_iter().enumerate() {
                if info.element_flags[i].intersects(ElementFlags::VARIADIC) && self.is_const_type_variable(e, depth) {
                    return true;
                }
            }
        }
        false
    }

    /// `getTypeFromInference`.
    fn type_from_inference(&mut self, info: InfoId) -> Option<TypeId> {
        let i = self.info(info).clone();
        if !i.candidates.is_empty() {
            return Some(self.get_union_type_ex(&i.candidates, UnionReduction::Subtype, None, None));
        }
        if !i.contra_candidates.is_empty() {
            return Some(self.get_intersection_type(&i.contra_candidates, None));
        }
        None
    }

    /// `getCommonSupertype`.
    pub(crate) fn get_common_supertype(&mut self, types: &[TypeId]) -> TypeId {
        if types.len() == 1 {
            return types[0];
        }
        let primary: Vec<TypeId> = types.iter().map(|t| self.filter_type(*t, |c, u| !c.flags(u).intersects(TypeFlags::NULLABLE))).collect();
        let supertype = if self.literal_types_with_same_base_type(&primary) { self.get_union_type(&primary) } else { self.single_common_supertype(&primary) };
        if primary == types {
            return supertype;
        }
        let nullable = self.combined_type_flags(types) & TypeFlags::NULLABLE;
        self.get_nullable_type(supertype, nullable)
    }

    /// `getCombinedTypeFlags`.
    fn combined_type_flags(&self, types: &[TypeId]) -> TypeFlags {
        let mut flags = TypeFlags::NONE;
        for t in types {
            if self.flags(*t).intersects(TypeFlags::UNION) {
                flags |= self.combined_type_flags(self.ty(*t).types());
            } else {
                flags |= self.flags(*t);
            }
        }
        flags
    }

    /// `getNullableType`.
    pub(crate) fn get_nullable_type(&mut self, t: TypeId, flags: TypeFlags) -> TypeId {
        let missing = flags & !self.flags(t) & TypeFlags::NULLABLE;
        if missing.is_empty() {
            return t;
        }
        let mut parts = vec![t];
        if missing.intersects(TypeFlags::UNDEFINED) {
            parts.push(self.undefined);
        }
        if missing.intersects(TypeFlags::NULL) {
            parts.push(self.null);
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
            if common.is_none() {
                common = Some(base);
            }
            if base == t || Some(base) != common {
                return false;
            }
        }
        true
    }

    /// `getBaseTypeOfLiteralType`.
    pub fn base_type_of_literal(&mut self, t: TypeId) -> TypeId {
        let f = self.flags(t);
        if f.intersects(TypeFlags::ENUM_LIKE) {
            return self.base_type_of_enum_like_type(t);
        }
        if f.intersects(TypeFlags::STRING_LITERAL | TypeFlags::TEMPLATE_LITERAL | TypeFlags::STRING_MAPPING) {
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

    /// `getSingleCommonSupertype`.
    fn single_common_supertype(&mut self, types: &[TypeId]) -> TypeId {
        let candidate = self.find_leftmost_type(types, Self::is_type_strict_subtype_of);
        if types.iter().all(|t| *t == candidate || self.is_type_strict_subtype_of(*t, candidate)) {
            return candidate;
        }
        self.find_leftmost_type(types, Self::is_type_subtype_of)
    }

    /// `findLeftmostType`.
    fn find_leftmost_type(&mut self, types: &[TypeId], f: fn(&mut Self, TypeId, TypeId) -> bool) -> TypeId {
        let mut candidate: Option<TypeId> = None;
        for &t in types {
            if candidate.is_none_or(|c| f(self, c, t)) {
                candidate = Some(t);
            }
        }
        candidate.unwrap_or(self.unknown)
    }

    /// `getCommonSubtype`.
    fn get_common_subtype(&mut self, types: &[TypeId]) -> TypeId {
        let mut subtype: Option<TypeId> = None;
        for &t in types {
            if subtype.is_none_or(|s| self.is_type_subtype_of(t, s)) {
                subtype = Some(t);
            }
        }
        subtype.unwrap_or(self.unknown)
    }
}

/// `typePredicateKindsMatch`.
fn type_predicate_kinds_match(a: &crate::flow::TypePredicate, b: &crate::flow::TypePredicate) -> bool {
    a.kind == b.kind && a.parameter_index == b.parameter_index
}
