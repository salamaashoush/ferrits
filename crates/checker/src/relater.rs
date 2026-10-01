//! `relater.go`: whether one type is related to another under one of the
//! five relations. The shape follows the Go source: `isTypeRelatedTo` and
//! `isSimpleTypeRelatedTo` answer what needs no structure;
//! `isRelatedTo` normalises and dispatches; unions and intersections are
//! decomposed; `recursiveTypeRelatedTo` caches results per relation and
//! assumes "maybe" for a pair already being compared, which is how
//! recursive types terminate; `structuredTypeRelatedTo` compares
//! references by their type arguments and objects by their members.

use rustc_hash::{FxHashMap, FxHashSet};

use crate::checker::Checker;
use crate::facts::TypeFacts;
use crate::symbol::SymbolFlags;
use crate::types::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Relation {
    Identity,
    Subtype,
    StrictSubtype,
    Assignable,
    Comparable,
}

/// `Ternary`: `True` is every bit, so `&` keeps the weakest answer.
type Ternary = u8;
const FALSE: Ternary = 0;
const MAYBE: Ternary = 3;
const TRUE: Ternary = 0xFF;

/// `IntersectionState`.
const IS_NONE: u8 = 0;
const IS_SOURCE: u8 = 1;
const IS_TARGET: u8 = 2;

/// `RecursionFlags`.
const RF_SOURCE: u8 = 1;
const RF_TARGET: u8 = 2;
const RF_BOTH: u8 = 3;

#[derive(Default)]
pub(crate) struct RelationCaches {
    results: FxHashMap<(Relation, TypeId, TypeId, u8), bool>,
}

/// One comparison's state (`Relater`).
struct Relater {
    relation: Relation,
    maybe_keys: Vec<(TypeId, TypeId, u8)>,
    maybe_set: FxHashSet<(TypeId, TypeId, u8)>,
    source_stack: Vec<TypeId>,
    target_stack: Vec<TypeId>,
    expanding: u8,
    count: i64,
    overflow: bool,
}

impl Relater {
    fn new(relation: Relation) -> Self {
        Relater {
            relation,
            maybe_keys: Vec::new(),
            maybe_set: FxHashSet::default(),
            source_stack: Vec::new(),
            target_stack: Vec::new(),
            expanding: 0,
            count: 16_000_000,
            overflow: false,
        }
    }
}

impl Checker<'_> {
    pub fn is_type_assignable_to(&mut self, source: TypeId, target: TypeId) -> bool {
        self.is_type_related_to(source, target, Relation::Assignable)
    }

    pub fn is_type_subtype_of(&mut self, source: TypeId, target: TypeId) -> bool {
        self.is_type_related_to(source, target, Relation::Subtype)
    }

    pub fn is_type_strict_subtype_of(&mut self, source: TypeId, target: TypeId) -> bool {
        self.is_type_related_to(source, target, Relation::StrictSubtype)
    }

    pub fn is_type_comparable_to(&mut self, source: TypeId, target: TypeId) -> bool {
        self.is_type_related_to(source, target, Relation::Comparable)
    }

    pub fn is_type_identical_to(&mut self, source: TypeId, target: TypeId) -> bool {
        self.is_type_related_to(source, target, Relation::Identity)
    }

    pub fn is_type_related_to(&mut self, source: TypeId, target: TypeId, relation: Relation) -> bool {
        let source = self.get_regular_type(source);
        let target = self.get_regular_type(target);
        if source == target {
            return true;
        }
        let (sf, tf) = (self.flags(source), self.flags(target));
        if relation != Relation::Identity {
            if (relation == Relation::Comparable && !tf.intersects(TypeFlags::NEVER) && self.is_simple_type_related_to(target, source, relation))
                || self.is_simple_type_related_to(source, target, relation)
            {
                return true;
            }
        } else if !(sf | tf).intersects(TypeFlags::UNION_OR_INTERSECTION | TypeFlags::INDEXED_ACCESS | TypeFlags::CONDITIONAL | TypeFlags::SUBSTITUTION) {
            if sf != tf {
                return false;
            }
            if sf.intersects(TypeFlags::INTRINSIC) {
                return true;
            }
        }
        if sf.intersects(TypeFlags::OBJECT)
            && tf.intersects(TypeFlags::OBJECT)
            && let Some(r) = self.relation_caches.results.get(&(relation, source, target, IS_NONE))
        {
            return *r;
        }
        if sf.intersects(TypeFlags::STRUCTURED_OR_INSTANTIABLE) || tf.intersects(TypeFlags::STRUCTURED_OR_INSTANTIABLE) {
            let mut r = Relater::new(relation);
            return self.is_related_to(&mut r, source, target, RF_BOTH, IS_NONE) != FALSE;
        }
        false
    }

    /// `isSimpleTypeRelatedTo`.
    fn is_simple_type_related_to(&mut self, source: TypeId, target: TypeId, relation: Relation) -> bool {
        let s = self.flags(source);
        let t = self.flags(target);
        if t.intersects(TypeFlags::ANY) || s.intersects(TypeFlags::NEVER) {
            return true;
        }
        if t.intersects(TypeFlags::UNKNOWN) && !(relation == Relation::StrictSubtype && s.intersects(TypeFlags::ANY)) {
            return true;
        }
        if t.intersects(TypeFlags::NEVER) {
            return false;
        }
        if s.intersects(TypeFlags::STRING_LIKE) && t.intersects(TypeFlags::STRING) {
            return true;
        }
        if s.intersects(TypeFlags::NUMBER_LIKE) && t.intersects(TypeFlags::NUMBER) {
            return true;
        }
        if s.intersects(TypeFlags::BIG_INT_LIKE) && t.intersects(TypeFlags::BIG_INT) {
            return true;
        }
        if s.intersects(TypeFlags::BOOLEAN_LIKE) && t.intersects(TypeFlags::BOOLEAN) {
            return true;
        }
        if s.intersects(TypeFlags::ES_SYMBOL_LIKE) && t.intersects(TypeFlags::ES_SYMBOL) {
            return true;
        }
        if s.intersects(TypeFlags::UNDEFINED) && t.intersects(TypeFlags::UNDEFINED | TypeFlags::VOID) {
            return true;
        }
        if s.intersects(TypeFlags::NULL) && t.intersects(TypeFlags::NULL) {
            return true;
        }
        if s.intersects(TypeFlags::OBJECT)
            && t.intersects(TypeFlags::NON_PRIMITIVE)
            && !(relation == Relation::StrictSubtype && self.is_empty_anonymous_object_type(source) && !self.object_flags(source).intersects(ObjectFlags::FRESH_LITERAL))
        {
            return true;
        }
        if matches!(relation, Relation::Assignable | Relation::Comparable) {
            if s.intersects(TypeFlags::ANY) {
                return true;
            }
            if s.intersects(TypeFlags::NUMBER) && t.intersects(TypeFlags::ENUM) {
                return true;
            }
            if self.is_unknown_like_union(target) {
                return true;
            }
        }
        false
    }

    fn is_empty_anonymous_object_type(&mut self, t: TypeId) -> bool {
        self.object_flags(t).intersects(ObjectFlags::ANONYMOUS) && self.is_empty_object_type(t)
    }

    /// `{} | null | undefined`, which everything is assignable to.
    fn is_unknown_like_union(&mut self, t: TypeId) -> bool {
        if !self.flags(t).intersects(TypeFlags::UNION) {
            return false;
        }
        let members = self.ty(t).types().to_vec();
        members.len() == 3
            && members.iter().any(|m| self.flags(*m).intersects(TypeFlags::NULL))
            && members.iter().any(|m| self.flags(*m).intersects(TypeFlags::UNDEFINED))
            && members.contains(&self.empty_object)
    }

    /// `isRelatedTo`.
    fn is_related_to(&mut self, r: &mut Relater, original_source: TypeId, original_target: TypeId, rf: u8, is: u8) -> Ternary {
        if original_source == original_target {
            return TRUE;
        }
        let (osf, otf) = (self.flags(original_source), self.flags(original_target));
        if osf.intersects(TypeFlags::OBJECT) && otf.intersects(TypeFlags::PRIMITIVE) {
            if (r.relation == Relation::Comparable && !otf.intersects(TypeFlags::NEVER) && self.is_simple_type_related_to(original_target, original_source, r.relation))
                || self.is_simple_type_related_to(original_source, original_target, r.relation)
            {
                return TRUE;
            }
            return FALSE;
        }
        let source = self.normalized_type(original_source);
        let mut target = self.normalized_type(original_target);
        if source == target {
            return TRUE;
        }
        let (sf, tf) = (self.flags(source), self.flags(target));
        if r.relation == Relation::Identity {
            if sf != tf {
                return FALSE;
            }
            if sf.intersects(TypeFlags::INTRINSIC) {
                return TRUE;
            }
            return self.recursive_type_related_to(r, source, target, IS_NONE, rf);
        }
        if sf.intersects(TypeFlags::TYPE_PARAMETER) && self.constraint_of_type_parameter(source) == Some(target) {
            return TRUE;
        }
        // A non-nullable source against `T | null | undefined`: the `T`.
        if sf.intersects(TypeFlags::DEFINITELY_NON_NULLABLE) && tf.intersects(TypeFlags::UNION) {
            let types = self.ty(target).types().to_vec();
            let candidate = match types.as_slice() {
                [a, b] if self.flags(*a).intersects(TypeFlags::NULLABLE) => Some(*b),
                [a, b, c] if self.flags(*a).intersects(TypeFlags::NULLABLE) && self.flags(*b).intersects(TypeFlags::NULLABLE) => Some(*c),
                _ => None,
            };
            if let Some(c) = candidate
                && !self.flags(c).intersects(TypeFlags::NULLABLE)
            {
                target = self.normalized_type(c);
                if source == target {
                    return TRUE;
                }
            }
        }
        let tf = self.flags(target);
        if (r.relation == Relation::Comparable && !tf.intersects(TypeFlags::NEVER) && self.is_simple_type_related_to(target, source, r.relation))
            || self.is_simple_type_related_to(source, target, r.relation)
        {
            return TRUE;
        }
        if sf.intersects(TypeFlags::STRUCTURED_OR_INSTANTIABLE) || tf.intersects(TypeFlags::STRUCTURED_OR_INSTANTIABLE) {
            let excess = is & IS_TARGET == 0
                && self.object_flags(source).intersects(ObjectFlags::OBJECT_LITERAL)
                && self.object_flags(source).intersects(ObjectFlags::FRESH_LITERAL);
            if excess && self.has_excess_properties(source, target) {
                return FALSE;
            }
            let common = (r.relation != Relation::Comparable || self.flags(source).intersects(TypeFlags::UNIT))
                && is & IS_TARGET == 0
                && sf.intersects(TypeFlags::PRIMITIVE | TypeFlags::OBJECT | TypeFlags::INTERSECTION)
                && tf.intersects(TypeFlags::OBJECT | TypeFlags::INTERSECTION)
                && self.is_weak_type(target)
                && (!self.get_properties_of_type(source).is_empty() || self.has_call_or_construct_signatures(source));
            if common && !self.has_common_properties(source, target) {
                return FALSE;
            }
            let skip_caching = (sf.intersects(TypeFlags::UNION) && self.ty(source).types().len() < 4 && !tf.intersects(TypeFlags::UNION))
                || (tf.intersects(TypeFlags::UNION) && self.ty(target).types().len() < 4 && !sf.intersects(TypeFlags::STRUCTURED_OR_INSTANTIABLE));
            let result = if skip_caching {
                self.union_or_intersection_related_to(r, source, target, is)
            } else {
                self.recursive_type_related_to(r, source, target, is, rf)
            };
            if result != FALSE {
                return result;
            }
        }
        FALSE
    }

    /// `getNormalizedType`: a fresh literal as its regular form; an indexed
    /// access or a conditional type simplified where it can be.
    fn normalized_type(&mut self, t: TypeId) -> TypeId {
        let t = self.get_regular_type(t);
        let mut cur = t;
        for _ in 0..8 {
            let next = if self.object_flags(cur).intersects(ObjectFlags::FRESH_LITERAL) {
                self.regular_object_literal(cur)
            } else {
                cur
            };
            if next == cur {
                break;
            }
            cur = next;
        }
        cur
    }

    /// An object literal's type with its freshness taken off.
    pub(crate) fn regular_object_literal(&mut self, t: TypeId) -> TypeId {
        if !self.object_flags(t).intersects(ObjectFlags::FRESH_LITERAL) {
            return t;
        }
        if let Some(r) = self.regular_literals.get(&t) {
            return *r;
        }
        let mut copy = self.ty(t).clone();
        copy.object_flags = copy.object_flags.without(ObjectFlags::FRESH_LITERAL);
        let id = self.add(copy);
        if let Some(res) = self.resolved.get(&t).cloned() {
            self.resolved.insert(id, res);
        }
        self.regular_literals.insert(t, id);
        id
    }

    fn has_call_or_construct_signatures(&mut self, t: TypeId) -> bool {
        let a = self.apparent_type(t);
        if !self.flags(a).intersects(TypeFlags::OBJECT) {
            return false;
        }
        let r = self.resolve_structured_type_members(a);
        !r.call_signatures.is_empty() || !r.construct_signatures.is_empty()
    }

    /// `isWeakType`: an object type whose every property is optional and
    /// which has no signatures or index signatures.
    fn is_weak_type(&mut self, t: TypeId) -> bool {
        if self.flags(t).intersects(TypeFlags::OBJECT) {
            let r = self.resolve_structured_type_members(t);
            return r.call_signatures.is_empty()
                && r.construct_signatures.is_empty()
                && r.index_infos.is_empty()
                && !r.properties.is_empty()
                && r.properties.iter().all(|p| self.symbols.get(*p).flags.intersects(SymbolFlags::OPTIONAL));
        }
        if self.flags(t).intersects(TypeFlags::INTERSECTION) {
            let members = self.ty(t).types().to_vec();
            return members.into_iter().all(|m| self.is_weak_type(m));
        }
        false
    }

    fn has_common_properties(&mut self, source: TypeId, target: TypeId) -> bool {
        let props = self.get_properties_of_type(source);
        for p in props {
            let name = self.symbols.get(p).name.clone();
            if self.get_property_of_type(target, &name).is_some() {
                return true;
            }
        }
        false
    }

    /// `hasExcessProperties`: a fresh object literal naming a property the
    /// target does not have.
    fn has_excess_properties(&mut self, source: TypeId, target: TypeId) -> bool {
        let tf = self.flags(target);
        if !tf.intersects(TypeFlags::OBJECT | TypeFlags::INTERSECTION | TypeFlags::UNION) {
            return false;
        }
        if tf.intersects(TypeFlags::UNION) {
            let members = self.ty(target).types().to_vec();
            if members.iter().any(|m| !self.flags(*m).intersects(TypeFlags::OBJECT)) {
                return false;
            }
        }
        if self.object_flags(target).intersects(ObjectFlags::OBJECT_LITERAL) && !tf.intersects(TypeFlags::UNION) {
            // Literal into literal is the usual structural check.
        }
        let props = self.get_properties_of_type(source);
        for p in props {
            let name = self.symbols.get(p).name.clone();
            if !self.is_known_property(target, &name) {
                return true;
            }
        }
        false
    }

    fn is_known_property(&mut self, target: TypeId, name: &str) -> bool {
        let tf = self.flags(target);
        if tf.intersects(TypeFlags::UNION_OR_INTERSECTION) {
            let members = self.ty(target).types().to_vec();
            return members.into_iter().any(|m| self.is_known_property(m, name));
        }
        if !tf.intersects(TypeFlags::OBJECT) {
            return true;
        }
        let r = self.resolve_structured_type_members(target);
        if !r.index_infos.is_empty() {
            return true;
        }
        if r.properties.iter().any(|p| self.symbols.get(*p).name == name) {
            return true;
        }
        // An empty target (`{}`, `object`) admits anything.
        r.properties.is_empty() && r.call_signatures.is_empty() && r.construct_signatures.is_empty()
    }

    /// `unionOrIntersectionRelatedTo`.
    fn union_or_intersection_related_to(&mut self, r: &mut Relater, source: TypeId, target: TypeId, is: u8) -> Ternary {
        let (sf, tf) = (self.flags(source), self.flags(target));
        if sf.intersects(TypeFlags::UNION) {
            if r.relation == Relation::Comparable {
                return self.some_type_related_to_type(r, source, target, is);
            }
            return self.each_type_related_to_type(r, source, target, is);
        }
        if tf.intersects(TypeFlags::UNION) {
            let s = self.regular_object_literal(source);
            return self.type_related_to_some_type(r, s, target, is);
        }
        if tf.intersects(TypeFlags::INTERSECTION) {
            return self.type_related_to_each_type(r, source, target, IS_TARGET);
        }
        self.some_type_related_to_type(r, source, target, IS_SOURCE)
    }

    fn some_type_related_to_type(&mut self, r: &mut Relater, source: TypeId, target: TypeId, is: u8) -> Ternary {
        let types = self.ty(source).types().to_vec();
        if self.flags(source).intersects(TypeFlags::UNION) && types.contains(&target) {
            return TRUE;
        }
        for t in types {
            let related = self.is_related_to(r, t, target, RF_SOURCE, is);
            if related != FALSE {
                return related;
            }
        }
        FALSE
    }

    fn each_type_related_to_type(&mut self, r: &mut Relater, source: TypeId, target: TypeId, is: u8) -> Ternary {
        let mut result = TRUE;
        let types = self.ty(source).types().to_vec();
        for t in types {
            let related = self.is_related_to(r, t, target, RF_SOURCE, is);
            if related == FALSE {
                return FALSE;
            }
            result &= related;
        }
        result
    }

    fn type_related_to_some_type(&mut self, r: &mut Relater, source: TypeId, target: TypeId, is: u8) -> Ternary {
        let types = self.ty(target).types().to_vec();
        if types.contains(&source) {
            return TRUE;
        }
        let sf = self.flags(source);
        if r.relation != Relation::Comparable
            && self.object_flags(target).intersects(ObjectFlags::PRIMITIVE_UNION)
            && !sf.intersects(TypeFlags::ENUM_LITERAL)
            && (sf.intersects(TypeFlags::STRING_LITERAL | TypeFlags::BOOLEAN_LITERAL | TypeFlags::BIG_INT_LITERAL)
                || (matches!(r.relation, Relation::Subtype | Relation::StrictSubtype) && sf.intersects(TypeFlags::NUMBER_LITERAL)))
        {
            let alternate = if self.is_fresh_literal(source) { self.get_regular_type(source) } else { self.get_fresh_literal(source) };
            let primitive = if sf.intersects(TypeFlags::STRING_LITERAL) {
                Some(self.string)
            } else if sf.intersects(TypeFlags::NUMBER_LITERAL) {
                Some(self.number)
            } else if sf.intersects(TypeFlags::BIG_INT_LITERAL) {
                Some(self.bigint)
            } else {
                None
            };
            return if primitive.is_some_and(|p| types.contains(&p)) || types.contains(&alternate) { TRUE } else { FALSE };
        }
        for t in types {
            let related = self.is_related_to(r, source, t, RF_TARGET, is);
            if related != FALSE {
                return related;
            }
        }
        FALSE
    }

    fn type_related_to_each_type(&mut self, r: &mut Relater, source: TypeId, target: TypeId, is: u8) -> Ternary {
        let mut result = TRUE;
        let types = self.ty(target).types().to_vec();
        for t in types {
            let related = self.is_related_to(r, source, t, RF_TARGET, is);
            if related == FALSE {
                return FALSE;
            }
            result &= related;
        }
        result
    }

    fn each_type_related_to_some_type(&mut self, r: &mut Relater, source: TypeId, target: TypeId) -> Ternary {
        let mut result = TRUE;
        let types = self.ty(source).types().to_vec();
        for t in types {
            let related = self.type_related_to_some_type(r, t, target, IS_NONE);
            if related == FALSE {
                return FALSE;
            }
            result &= related;
        }
        result
    }

    /// `recursiveTypeRelatedTo`: cached per relation, and "maybe" for a pair
    /// already on the stack.
    fn recursive_type_related_to(&mut self, r: &mut Relater, source: TypeId, target: TypeId, is: u8, rf: u8) -> Ternary {
        if r.overflow {
            return FALSE;
        }
        let key = (source, target, is);
        if let Some(ok) = self.relation_caches.results.get(&(r.relation, source, target, is)) {
            return if *ok { TRUE } else { FALSE };
        }
        if r.count <= 0 {
            r.overflow = true;
            return FALSE;
        }
        if r.maybe_set.contains(&key) {
            return MAYBE;
        }
        if r.source_stack.len() >= 100 || r.target_stack.len() >= 100 {
            return MAYBE;
        }
        let maybe_start = r.maybe_keys.len();
        r.maybe_keys.push(key);
        r.maybe_set.insert(key);
        let save_expanding = r.expanding;
        if rf & RF_SOURCE != 0 {
            r.source_stack.push(source);
            if r.expanding & 1 == 0 && self.is_deeply_nested_type(source, &r.source_stack, 3) {
                r.expanding |= 1;
            }
        }
        if rf & RF_TARGET != 0 {
            r.target_stack.push(target);
            if r.expanding & 2 == 0 && self.is_deeply_nested_type(target, &r.target_stack, 3) {
                r.expanding |= 2;
            }
        }
        let result = if r.expanding == 3 { MAYBE } else { self.structured_type_related_to(r, source, target, is) };
        if rf & RF_SOURCE != 0 {
            r.source_stack.pop();
        }
        if rf & RF_TARGET != 0 {
            r.target_stack.pop();
        }
        r.expanding = save_expanding;
        if result != FALSE {
            if result == TRUE || (r.source_stack.is_empty() && r.target_stack.is_empty()) {
                self.reset_maybe_stack(r, maybe_start, result == TRUE || result == MAYBE);
            }
        } else {
            self.relation_caches.results.insert((r.relation, source, target, is), false);
            r.count -= 1;
            self.reset_maybe_stack(r, maybe_start, false);
        }
        result
    }

    fn reset_maybe_stack(&mut self, r: &mut Relater, start: usize, succeeded: bool) {
        for k in r.maybe_keys.drain(start..) {
            r.maybe_set.remove(&k);
            if succeeded {
                self.relation_caches.results.insert((r.relation, k.0, k.1, k.2), true);
                r.count -= 1;
            }
        }
    }

    /// `isDeeplyNestedType`: the same recursion identity three or more
    /// times on the stack, each deeper than the last.
    fn is_deeply_nested_type(&self, t: TypeId, stack: &[TypeId], max: usize) -> bool {
        if stack.len() < max {
            return false;
        }
        let Some(id) = self.recursion_identity(t) else { return false };
        stack.iter().filter(|s| self.recursion_identity(**s) == Some(id)).count() >= max
    }

    fn recursion_identity(&self, t: TypeId) -> Option<u64> {
        let ty = self.ty(t);
        match &ty.data {
            TypeData::Object(ObjectKind::Reference { target, .. }) => {
                if let Some(s) = ty.symbol {
                    return Some(u64::from(s.0) << 1);
                }
                Some((u64::from(target.0) << 1) | 1)
            }
            TypeData::Object(ObjectKind::Anonymous { .. }) => ty.symbol.map(|s| u64::from(s.0) << 1),
            TypeData::IndexedAccess { object, .. } => self.recursion_identity(*object),
            _ => None,
        }
    }

    /// `structuredTypeRelatedTo` and its worker, to the depth the ported
    /// type forms reach.
    fn structured_type_related_to(&mut self, r: &mut Relater, source: TypeId, target: TypeId, is: u8) -> Ternary {
        let mut result = self.structured_type_related_to_worker(r, source, target, is);
        if r.relation != Relation::Identity
            && result == FALSE
            && (self.flags(source).intersects(TypeFlags::INTERSECTION)
                || (self.flags(source).intersects(TypeFlags::TYPE_PARAMETER) && self.flags(target).intersects(TypeFlags::UNION)))
        {
            // A type parameter's or an intersection's constraint as a whole.
            if let Some(c) = self.base_constraint_of_type(source)
                && c != source
            {
                result = self.is_related_to(r, c, target, RF_SOURCE, is);
            }
        }
        result
    }

    fn structured_type_related_to_worker(&mut self, r: &mut Relater, source: TypeId, target: TypeId, is: u8) -> Ternary {
        let (sf, tf) = (self.flags(source), self.flags(target));
        if r.relation == Relation::Identity {
            if sf.intersects(TypeFlags::UNION_OR_INTERSECTION) {
                let mut result = self.each_type_related_to_some_type(r, source, target);
                if result != FALSE {
                    result &= self.each_type_related_to_some_type(r, target, source);
                }
                return result;
            }
            match (self.ty(source).data.clone(), self.ty(target).data.clone()) {
                (TypeData::Index { target: a }, TypeData::Index { target: b }) => return self.is_related_to(r, a, b, RF_BOTH, IS_NONE),
                (TypeData::IndexedAccess { object: so, index: si }, TypeData::IndexedAccess { object: to, index: ti }) => {
                    let mut result = self.is_related_to(r, so, to, RF_BOTH, IS_NONE);
                    if result != FALSE {
                        result &= self.is_related_to(r, si, ti, RF_BOTH, IS_NONE);
                    }
                    if result != FALSE {
                        return result;
                    }
                }
                _ => {}
            }
            if !sf.intersects(TypeFlags::OBJECT) {
                return FALSE;
            }
        } else if sf.intersects(TypeFlags::UNION_OR_INTERSECTION) || tf.intersects(TypeFlags::UNION_OR_INTERSECTION) {
            let result = self.union_or_intersection_related_to(r, source, target, is);
            if result != FALSE {
                return result;
            }
            if !(sf.intersects(TypeFlags::INSTANTIABLE)
                || (sf.intersects(TypeFlags::OBJECT) && tf.intersects(TypeFlags::UNION))
                || (sf.intersects(TypeFlags::INTERSECTION) && tf.intersects(TypeFlags::OBJECT | TypeFlags::UNION | TypeFlags::INSTANTIABLE)))
            {
                return FALSE;
            }
        }
        // Two instantiations of one alias compare by their arguments.
        if let (Some(sa), Some(ta)) = (self.ty(source).alias.clone(), self.ty(target).alias.clone())
            && sa.symbol == ta.symbol
            && !sa.args.is_empty()
            && sa.args.len() == ta.args.len()
            && sf.intersects(TypeFlags::OBJECT | TypeFlags::CONDITIONAL)
        {
            let result = self.type_arguments_related_to(r, &sa.args, &ta.args, is);
            if result != FALSE {
                return result;
            }
        }
        match self.ty(target).data.clone() {
            TypeData::IndexedAccess { object: to, index: ti } => {
                if let TypeData::IndexedAccess { object: so, index: si } = self.ty(source).data.clone() {
                    let mut result = self.is_related_to(r, so, to, RF_BOTH, IS_NONE);
                    if result != FALSE {
                        result &= self.is_related_to(r, si, ti, RF_BOTH, IS_NONE);
                    }
                    if result != FALSE {
                        return result;
                    }
                }
            }
            TypeData::Index { target: tt } => {
                if let TypeData::Index { target: st } = self.ty(source).data.clone() {
                    let result = self.is_related_to(r, tt, st, RF_BOTH, IS_NONE);
                    if result != FALSE {
                        return result;
                    }
                }
                if let Some(c) = self.constraint_of_type_parameter_opt(tt) {
                    let keys = self.get_index_type(c);
                    if self.is_related_to(r, source, keys, RF_TARGET, IS_NONE) == TRUE {
                        return TRUE;
                    }
                }
            }
            TypeData::TypeParameter { .. } if r.relation == Relation::Comparable && sf.intersects(TypeFlags::TYPE_PARAMETER) => {
                return match self.constraint_of_type_parameter(source) {
                    Some(c) if self.flags(c).intersects(TypeFlags::TYPE_PARAMETER) => self.is_related_to(r, c, target, RF_SOURCE, IS_NONE),
                    _ => FALSE,
                };
            }
            _ => {}
        }
        if sf.intersects(TypeFlags::TYPE_VARIABLE) {
            if !(sf.intersects(TypeFlags::INDEXED_ACCESS) && tf.intersects(TypeFlags::INDEXED_ACCESS)) {
                let constraint = self.constraint_of_type(source).unwrap_or(self.unknown);
                let result = self.is_related_to(r, constraint, target, RF_SOURCE, is);
                if result != FALSE {
                    return result;
                }
            }
            return FALSE;
        }
        if sf.intersects(TypeFlags::INDEX) {
            let keys = self.get_union_type(&[self.string, self.number, self.es_symbol]);
            return self.is_related_to(r, keys, target, RF_SOURCE, IS_NONE);
        }
        // An empty object literal is a partial of anything.
        let source_is_primitive = sf.intersects(TypeFlags::PRIMITIVE);
        let source = if r.relation != Relation::Identity { self.apparent_type(source) } else { source };
        let sf = self.flags(source);
        if let (TypeData::Object(ObjectKind::Reference { target: st, args: sa }), TypeData::Object(ObjectKind::Reference { target: tt, args: ta })) =
            (self.ty(source).data.clone(), self.ty(target).data.clone())
            && st == tt
            && !self.is_tuple_target(st)
        {
            let variances = self.get_variances(st);
            let result = self.type_arguments_related_to_with(r, &sa, &ta, &variances, is);
            if result != FALSE {
                return result;
            }
            if variances.iter().all(|v| *v != Variance::Bivariant) {
                return FALSE;
            }
        }
        // Into an array: the element types, where the source is an array or
        // a tuple of the right mutability.
        if let Some(te) = self.array_element_type(target) {
            let target_readonly = self.is_readonly_array(target);
            let source_array_like = self.array_element_type(source).is_some() || self.is_tuple_type(source);
            let source_readonly = self.is_readonly_array(source) || self.is_readonly_tuple(source);
            if source_array_like && (target_readonly || !source_readonly) {
                let se = self.element_union(source);
                return self.is_related_to(r, se, te, RF_BOTH, is);
            }
        }
        if sf.intersects(TypeFlags::OBJECT | TypeFlags::INTERSECTION) && self.flags(target).intersects(TypeFlags::OBJECT) {
            let mut result = self.properties_related_to(r, source, target, is);
            if result != FALSE {
                result &= self.signatures_related_to(r, source, target, false);
                if result != FALSE {
                    result &= self.signatures_related_to(r, source, target, true);
                    if result != FALSE {
                        result &= self.index_signatures_related_to(r, source, target, source_is_primitive, is);
                    }
                }
            }
            return result;
        }
        FALSE
    }

    fn is_tuple_target(&self, t: TypeId) -> bool {
        matches!(self.ty(t).data, TypeData::Object(ObjectKind::TupleTarget { .. }))
    }

    pub(crate) fn is_tuple_type(&self, t: TypeId) -> bool {
        matches!(&self.ty(t).data, TypeData::Object(ObjectKind::Reference { target, .. }) if self.is_tuple_target(*target))
    }

    fn is_readonly_tuple(&self, t: TypeId) -> bool {
        match &self.ty(t).data {
            TypeData::Object(ObjectKind::Reference { target, .. }) => {
                matches!(self.ty(*target).data, TypeData::Object(ObjectKind::TupleTarget { readonly: true, .. }))
            }
            _ => false,
        }
    }

    fn is_readonly_array(&self, t: TypeId) -> bool {
        match &self.ty(t).data {
            TypeData::Object(ObjectKind::Reference { target, .. }) => {
                self.ty(*target).symbol.is_some_and(|s| self.symbols.get(s).name == "ReadonlyArray")
            }
            _ => false,
        }
    }

    /// An array's element, or the union of a tuple's.
    fn element_union(&mut self, t: TypeId) -> TypeId {
        if let Some(e) = self.array_element_type(t) {
            return e;
        }
        if let TypeData::Object(ObjectKind::Reference { args, .. }) = self.ty(t).data.clone() {
            return self.get_union_type(&args);
        }
        self.any
    }

    fn constraint_of_type_parameter_opt(&mut self, t: TypeId) -> Option<TypeId> {
        if self.flags(t).intersects(TypeFlags::TYPE_PARAMETER) { self.constraint_of_type_parameter(t) } else { None }
    }

    /// `getConstraintOfType` for a type variable.
    fn constraint_of_type(&mut self, t: TypeId) -> Option<TypeId> {
        match self.ty(t).data.clone() {
            TypeData::TypeParameter { .. } => self.constraint_of_type_parameter(t),
            TypeData::IndexedAccess { object, index } => {
                let o = self.base_constraint_of_type(object).unwrap_or(object);
                let i = self.base_constraint_of_type(index).unwrap_or(index);
                if o == object && i == index {
                    return None;
                }
                Some(self.get_indexed_access_type(o, i))
            }
            _ => None,
        }
    }

    fn type_arguments_related_to(&mut self, r: &mut Relater, sources: &[TypeId], targets: &[TypeId], is: u8) -> Ternary {
        let variances = vec![Variance::Covariant; sources.len()];
        self.type_arguments_related_to_with(r, sources, targets, &variances, is)
    }

    /// `typeArgumentsRelatedTo`.
    fn type_arguments_related_to_with(&mut self, r: &mut Relater, sources: &[TypeId], targets: &[TypeId], variances: &[Variance], is: u8) -> Ternary {
        if sources.len() != targets.len() && r.relation == Relation::Identity {
            return FALSE;
        }
        let mut result = TRUE;
        for i in 0..sources.len().min(targets.len()) {
            let v = variances.get(i).copied().unwrap_or(Variance::Covariant);
            let (s, t) = (sources[i], targets[i]);
            let related = match v {
                Variance::Independent => continue,
                Variance::Covariant => self.is_related_to(r, s, t, RF_BOTH, is),
                Variance::Contravariant => self.is_related_to(r, t, s, RF_BOTH, is),
                Variance::Bivariant => {
                    let x = self.is_related_to(r, t, s, RF_BOTH, IS_NONE);
                    if x == FALSE { self.is_related_to(r, s, t, RF_BOTH, is) } else { x }
                }
                Variance::Invariant => {
                    let x = self.is_related_to(r, s, t, RF_BOTH, is);
                    if x == FALSE { FALSE } else { x & self.is_related_to(r, t, s, RF_BOTH, is) }
                }
            };
            if related == FALSE {
                return FALSE;
            }
            result &= related;
        }
        result
    }

    /// `propertiesRelatedTo`: every property the target requires is in the
    /// source, and each the source has is related to the target's.
    fn properties_related_to(&mut self, r: &mut Relater, source: TypeId, target: TypeId, is: u8) -> Ternary {
        if r.relation == Relation::Identity {
            return self.properties_identical_to(r, source, target);
        }
        let mut result = TRUE;
        if self.is_tuple_type(target) {
            if !self.is_tuple_type(source) && self.array_element_type(source).is_none() {
                // An object against a tuple is the structural walk below.
            } else if let (Some((s_flags, _)), Some((t_flags, t_ro))) = (self.tuple_shape(source), self.tuple_shape(target)) {
                if self.is_readonly_tuple(source) && !t_ro {
                    return FALSE;
                }
                let s_min = s_flags.iter().filter(|f| f.intersects(ElementFlags::REQUIRED)).count();
                let t_min = t_flags.iter().filter(|f| f.intersects(ElementFlags::REQUIRED)).count();
                let t_variable = t_flags.iter().any(|f| f.intersects(ElementFlags::VARIABLE));
                let s_variable = s_flags.iter().any(|f| f.intersects(ElementFlags::VARIABLE));
                if !s_variable && s_flags.len() < t_min {
                    return FALSE;
                }
                if !t_variable && (s_variable || t_flags.len() < s_flags.len() || t_flags.len() < s_min) {
                    return FALSE;
                }
                let sa = self.type_arguments(source);
                let ta = self.type_arguments(target);
                for (i, st) in sa.iter().enumerate() {
                    let ti = if i < ta.len() {
                        if t_flags[i].intersects(ElementFlags::VARIABLE) { ta.len() - 1 } else { i }
                    } else if t_variable {
                        ta.len() - 1
                    } else {
                        return FALSE;
                    };
                    if t_flags[ti].intersects(ElementFlags::REQUIRED) && !s_flags[i].intersects(ElementFlags::REQUIRED) {
                        return FALSE;
                    }
                    let related = self.is_related_to(r, *st, ta[ti], RF_BOTH, is);
                    if related == FALSE {
                        return FALSE;
                    }
                    result &= related;
                }
                return result;
            } else if self.array_element_type(source).is_some() {
                // An array is never a fixed tuple.
                let (t_flags, _) = self.tuple_shape(target).unwrap_or_default();
                if t_flags.iter().any(|f| f.intersects(ElementFlags::REQUIRED)) || !t_flags.iter().any(|f| f.intersects(ElementFlags::VARIABLE)) {
                    return FALSE;
                }
            }
        }
        let require_optional = matches!(r.relation, Relation::Subtype | Relation::StrictSubtype)
            && !self.object_flags(source).intersects(ObjectFlags::OBJECT_LITERAL)
            && !self.is_tuple_type(source);
        let target_props = self.get_properties_of_type(target);
        for tp in &target_props {
            let tsym = self.symbols.get(*tp).clone();
            if tsym.flags.intersects(SymbolFlags::PROTOTYPE) {
                continue;
            }
            match self.get_property_of_type(source, &tsym.name) {
                Some(sp) => {
                    if sp == *tp {
                        continue;
                    }
                    let st = self.get_type_of_symbol(sp);
                    let mut tt = self.get_type_of_symbol(*tp);
                    if self.flags(tt).intersects(TypeFlags::ANY_OR_UNKNOWN) && r.relation != Relation::StrictSubtype {
                        continue;
                    }
                    let source_optional = self.symbols.get(sp).flags.intersects(SymbolFlags::OPTIONAL);
                    let target_optional = tsym.flags.intersects(SymbolFlags::OPTIONAL);
                    if !source_optional && target_optional {
                        tt = self.get_union_type(&[tt, self.undefined]);
                    }
                    let related = self.is_related_to(r, st, tt, RF_BOTH, is);
                    if related == FALSE {
                        return FALSE;
                    }
                    if source_optional && !target_optional {
                        return FALSE;
                    }
                    result &= related;
                }
                None => {
                    if !tsym.flags.intersects(SymbolFlags::OPTIONAL) || require_optional {
                        return FALSE;
                    }
                }
            }
        }
        result
    }

    fn properties_identical_to(&mut self, r: &mut Relater, source: TypeId, target: TypeId) -> Ternary {
        let sp = self.get_properties_of_type(source);
        let tp = self.get_properties_of_type(target);
        if sp.len() != tp.len() {
            return FALSE;
        }
        let mut result = TRUE;
        for p in sp {
            let name = self.symbols.get(p).name.clone();
            let Some(q) = self.get_property_of_type(target, &name) else { return FALSE };
            let (a, b) = (self.get_type_of_symbol(p), self.get_type_of_symbol(q));
            let related = self.is_related_to(r, a, b, RF_BOTH, IS_NONE);
            if related == FALSE {
                return FALSE;
            }
            result &= related;
        }
        result
    }

    fn tuple_shape(&self, t: TypeId) -> Option<(Vec<ElementFlags>, bool)> {
        let TypeData::Object(ObjectKind::Reference { target, .. }) = &self.ty(t).data else { return None };
        match &self.ty(*target).data {
            TypeData::Object(ObjectKind::TupleTarget { element_flags, readonly, .. }) => Some((element_flags.clone(), *readonly)),
            _ => None,
        }
    }

    pub(crate) fn type_arguments(&self, t: TypeId) -> Vec<TypeId> {
        match &self.ty(t).data {
            TypeData::Object(ObjectKind::Reference { args, .. }) => args.clone(),
            _ => Vec::new(),
        }
    }

    /// `signaturesRelatedTo`: each target signature has a source signature
    /// related to it.
    fn signatures_related_to(&mut self, r: &mut Relater, source: TypeId, target: TypeId, construct: bool) -> Ternary {
        let sr = self.resolve_structured_type_members(source);
        let tr = self.resolve_structured_type_members(target);
        let (ss, ts) = if construct { (sr.construct_signatures, tr.construct_signatures) } else { (sr.call_signatures, tr.call_signatures) };
        if r.relation == Relation::Identity && ss.len() != ts.len() {
            return FALSE;
        }
        let mut result = TRUE;
        if ss.len() == 1 && ts.len() == 1 {
            return self.compare_signatures_related(r, ss[0], ts[0], false);
        }
        'outer: for t in &ts {
            for s in &ss {
                let related = self.compare_signatures_related(r, *s, *t, true);
                if related != FALSE {
                    result &= related;
                    continue 'outer;
                }
            }
            return FALSE;
        }
        result
    }

    /// `compareSignaturesRelated`.
    fn compare_signatures_related(&mut self, r: &mut Relater, source: SignatureId, target: SignatureId, erase: bool) -> Ternary {
        if source == target {
            return TRUE;
        }
        let tsig = self.signature(target).clone();
        let target_count = tsig.parameters.len();
        if !tsig.has_rest && self.signature(source).min_argument_count > target_count {
            return FALSE;
        }
        let mut source = source;
        if !self.signature(source).type_parameters.is_empty() {
            source = if erase || r.relation == Relation::Comparable {
                self.erased_signature(source)
            } else {
                self.instantiate_signature_in_context_of(source, target)
            };
        }
        let ssig = self.signature(source).clone();
        // Parameters of a method are compared both ways; of anything else
        // contravariantly, under strictFunctionTypes.
        let method_like = tsig.declaration.is_some_and(|d| {
            matches!(
                self.kind(d),
                oxc_ast::AstKind::MethodDefinition(_) | oxc_ast::AstKind::TSMethodSignature(_)
            )
        });
        let strict = !method_like;
        let source_count = ssig.parameters.len();
        let has_rest = ssig.has_rest || tsig.has_rest;
        let count = if has_rest { source_count.min(target_count).max(source_count.max(target_count)) } else { source_count.max(target_count) };
        let mut result = TRUE;
        for i in 0..count {
            let (Some(st), Some(tt)) = (self.signature_parameter_type(source, i), self.signature_parameter_type(target, i)) else { continue };
            if st == tt {
                continue;
            }
            let mut related = FALSE;
            if !strict {
                related = self.is_related_to(r, st, tt, RF_BOTH, IS_NONE);
            }
            if related == FALSE {
                related = self.is_related_to(r, tt, st, RF_BOTH, IS_NONE);
            }
            if related == FALSE {
                return FALSE;
            }
            result &= related;
        }
        let tr = self.return_type_of_signature(target);
        if tr == self.void || tr == self.any {
            return result;
        }
        let sr = self.return_type_of_signature(source);
        let related = self.is_related_to(r, sr, tr, RF_BOTH, IS_NONE);
        result & related
    }

    /// `getErasedSignature`: type parameters replaced by `any`.
    pub(crate) fn erased_signature(&mut self, s: SignatureId) -> SignatureId {
        let params = self.signature(s).type_parameters.clone();
        if params.is_empty() {
            return s;
        }
        let anys = vec![self.any; params.len()];
        let m = self.mapper(crate::mapper::Mapper::Array { sources: params, targets: anys });
        let inst = self.instantiate_signature(s, m);
        self.signatures[inst.0 as usize].type_parameters.clear();
        inst
    }

    /// `instantiateSignatureInContextOf`: a generic source's type parameters
    /// inferred from the target's parameter types.
    fn instantiate_signature_in_context_of(&mut self, source: SignatureId, target: SignatureId) -> SignatureId {
        let params = self.signature(source).type_parameters.clone();
        let mut inferences: FxHashMap<TypeId, Vec<TypeId>> = params.iter().map(|p| (*p, Vec::new())).collect();
        let n = self.signature(source).parameters.len().min(self.signature(target).parameters.len());
        for i in 0..n {
            let (Some(s), Some(t)) = (self.signature_parameter_type(source, i), self.signature_parameter_type(target, i)) else { continue };
            self.infer_from_types(t, s, &mut inferences, 0);
        }
        let targets: Vec<TypeId> = params
            .iter()
            .map(|p| {
                let c = inferences.get(p).cloned().unwrap_or_default();
                if c.is_empty() { self.unknown } else { self.get_union_type(&c) }
            })
            .collect();
        let m = self.mapper(crate::mapper::Mapper::Array { sources: params, targets });
        let inst = self.instantiate_signature(source, m);
        self.signatures[inst.0 as usize].type_parameters.clear();
        inst
    }

    /// `indexSignaturesRelatedTo`.
    fn index_signatures_related_to(&mut self, r: &mut Relater, source: TypeId, target: TypeId, source_is_primitive: bool, is: u8) -> Ternary {
        let tr = self.resolve_structured_type_members(target);
        let target_has_string = tr.index_infos.iter().any(|i| i.key == self.string);
        let mut result = TRUE;
        for info in &tr.index_infos {
            let related = if r.relation != Relation::StrictSubtype && !source_is_primitive && target_has_string && self.flags(info.value).intersects(TypeFlags::ANY) {
                TRUE
            } else {
                self.type_related_to_index_info(r, source, info, is)
            };
            if related == FALSE {
                return FALSE;
            }
            result &= related;
        }
        result
    }

    fn type_related_to_index_info(&mut self, r: &mut Relater, source: TypeId, info: &IndexInfo, is: u8) -> Ternary {
        let sr = self.resolve_structured_type_members(source);
        let applicable = sr
            .index_infos
            .iter()
            .find(|i| i.key == info.key || (info.key == self.string && i.key == self.number))
            .map(|i| i.value);
        if let Some(v) = applicable {
            return self.is_related_to(r, v, info.value, RF_BOTH, is);
        }
        if is & IS_SOURCE == 0 && self.is_object_type_with_inferable_index(source) {
            return self.members_related_to_index_info(r, source, info, is);
        }
        FALSE
    }

    /// `isObjectTypeWithInferableIndex`: an object or type literal, an enum
    /// or a namespace, whose members stand in for an index signature.
    fn is_object_type_with_inferable_index(&mut self, t: TypeId) -> bool {
        if self.flags(t).intersects(TypeFlags::INTERSECTION) {
            let members = self.ty(t).types().to_vec();
            return members.into_iter().all(|m| self.is_object_type_with_inferable_index(m));
        }
        let Some(s) = self.ty(t).symbol else { return false };
        let flags = self.symbols.get(s).flags;
        flags.intersects(SymbolFlags::OBJECT_LITERAL | SymbolFlags::TYPE_LITERAL | SymbolFlags::ENUM | SymbolFlags::VALUE_MODULE)
            && !flags.intersects(SymbolFlags::CLASS)
            && !self.has_call_or_construct_signatures(t)
    }

    fn members_related_to_index_info(&mut self, r: &mut Relater, source: TypeId, info: &IndexInfo, is: u8) -> Ternary {
        let mut result = TRUE;
        let props = self.get_properties_of_type(source);
        for p in props {
            let name = self.symbols.get(p).name.clone();
            let numeric = name.parse::<f64>().is_ok();
            if info.key == self.number && !numeric {
                continue;
            }
            let mut t = self.get_type_of_symbol(p);
            if self.symbols.get(p).flags.intersects(SymbolFlags::OPTIONAL) && info.key != self.number {
                t = self.get_type_with_facts(t, TypeFacts::NE_UNDEFINED);
            }
            let related = self.is_related_to(r, t, info.value, RF_BOTH, is);
            if related == FALSE {
                return FALSE;
            }
            result &= related;
        }
        let sr = self.resolve_structured_type_members(source);
        for i in sr.index_infos {
            let related = self.is_related_to(r, i.value, info.value, RF_BOTH, is);
            if related == FALSE {
                return FALSE;
            }
            result &= related;
        }
        result
    }
}

/// How a generic type's argument relates when two instantiations of it are
/// compared (`VarianceFlags`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Variance {
    Invariant,
    Covariant,
    Contravariant,
    Bivariant,
    Independent,
}

impl Checker<'_> {
    /// `getVariances`, measured as `tsc` measures them: the target
    /// instantiated with marker types, a super and a sub of each other, and
    /// the two instantiations compared both ways.
    pub(crate) fn get_variances(&mut self, target: TypeId) -> Vec<Variance> {
        if let Some(v) = self.variances.get(&target) {
            return v.clone();
        }
        let params = self.interface_type_parameters(target);
        // Arrays and the other readonly containers are covariant by
        // declaration in `tsc` too, before anything is measured.
        let name = self.ty(target).symbol.map(|s| self.symbols.get(s).name.clone()).unwrap_or_default();
        if matches!(name.as_str(), "Array" | "ReadonlyArray") {
            let v = vec![Variance::Covariant; params.len()];
            self.variances.insert(target, v.clone());
            return v;
        }
        // While measuring, a nested request for the same target answers
        // covariant, as `tsc`'s in-progress marker does.
        self.variances.insert(target, vec![Variance::Covariant; params.len()]);
        let mut out = Vec::with_capacity(params.len());
        for (i, _) in params.iter().enumerate() {
            let sup = self.marker_type(true);
            let sub = self.marker_type(false);
            let mut a = params.clone();
            let mut b = params.clone();
            a[i] = sup;
            b[i] = sub;
            let ta = self.create_type_reference(target, a);
            let tb = self.create_type_reference(target, b);
            let mut r = Relater::new(Relation::Assignable);
            let co = self.structured_type_related_to(&mut r, tb, ta, IS_NONE) != FALSE;
            let mut r = Relater::new(Relation::Assignable);
            let contra = self.structured_type_related_to(&mut r, ta, tb, IS_NONE) != FALSE;
            // Related both ways: independent where an unrelated marker is
            // related too, bivariant otherwise.
            let independent = co && contra && {
                let other = self.marker_type_other();
                let mut c = params.clone();
                c[i] = other;
                let tc = self.create_type_reference(target, c);
                let mut r = Relater::new(Relation::Assignable);
                self.structured_type_related_to(&mut r, tc, ta, IS_NONE) != FALSE
            };
            out.push(match (co, contra) {
                _ if independent => Variance::Independent,
                (true, true) => Variance::Bivariant,
                (true, false) => Variance::Covariant,
                (false, true) => Variance::Contravariant,
                (false, false) => Variance::Invariant,
            });
        }
        self.variances.insert(target, out.clone());
        out
    }

    /// A marker related to neither of the other two.
    fn marker_type_other(&mut self) -> TypeId {
        if let Some(t) = self.markers[2] {
            return t;
        }
        let t = self.add(Type::new(TypeFlags::TYPE_PARAMETER, TypeData::TypeParameter { constraint: None, is_this: false, target: None, mapper: None }));
        self.markers[2] = Some(t);
        t
    }

    /// The two marker types: `sub` is assignable to `sup` and not the other
    /// way round.
    fn marker_type(&mut self, sup: bool) -> TypeId {
        let key = if sup { 0 } else { 1 };
        if let Some(t) = self.markers[key] {
            return t;
        }
        let t = self.add(Type::new(TypeFlags::TYPE_PARAMETER, TypeData::TypeParameter { constraint: None, is_this: false, target: None, mapper: None }));
        self.markers[key] = Some(t);
        if !sup {
            let s = self.marker_type(true);
            if let TypeData::TypeParameter { constraint, .. } = &mut self.types[t.0 as usize].data {
                *constraint = Some(s);
            }
        }
        t
    }
}
