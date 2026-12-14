//! `relater.go`: whether one type is related to another under one of the
//! five relations. `isTypeRelatedTo` and `isSimpleTypeRelatedTo` answer
//! what needs no structure; `isRelatedTo` normalises and dispatches; unions
//! and intersections are decomposed; `recursiveTypeRelatedTo` caches results
//! per relation and assumes "maybe" for a pair already being compared, which
//! is how recursive types terminate; `structuredTypeRelatedTo` compares
//! references by their variances and everything else by its members.
//!
//! Diagnostics are not elaborated: every comparison runs as `tsc` runs one
//! with `reportErrors` false.

use std::rc::Rc;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::arrays::{end_element_count, start_element_count};
use crate::checker::Checker;
use crate::facts::TypeFacts;
use crate::mapped::{EXCLUDE_OPTIONAL, INCLUDE_OPTIONAL};
use crate::mapper::{Mapper, MapperId};
use crate::properties::modifier;
use crate::symbol::{CheckFlags, SymbolFlags, SymbolId};
use crate::types::*;

/// `SignatureCheckMode`.
pub(crate) const SC_NONE: u8 = 0;
pub(crate) const SC_BIVARIANT_CALLBACK: u8 = 1 << 0;
pub(crate) const SC_STRICT_CALLBACK: u8 = 1 << 1;
pub(crate) const SC_IGNORE_RETURN_TYPES: u8 = 1 << 2;
pub(crate) const SC_STRICT_ARITY: u8 = 1 << 3;
pub(crate) const SC_STRICT_TOP_SIGNATURE: u8 = 1 << 4;
pub(crate) const SC_CALLBACK: u8 = SC_BIVARIANT_CALLBACK | SC_STRICT_CALLBACK;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Relation {
    Identity,
    Subtype,
    StrictSubtype,
    Assignable,
    Comparable,
}

impl Relation {
    fn index(self) -> usize {
        self as usize
    }
}

/// `Ternary`: `True` is every bit, so `&` keeps the weakest answer.
pub(crate) type Ternary = u8;
pub(crate) const FALSE: Ternary = 0;
pub(crate) const UNKNOWN: Ternary = 1;
pub(crate) const MAYBE: Ternary = 3;
pub(crate) const TRUE: Ternary = 0xFF;

/// `IntersectionState`.
pub(crate) const IS_NONE: u8 = 0;
pub(crate) const IS_SOURCE: u8 = 1;
pub(crate) const IS_TARGET: u8 = 2;

/// `RecursionFlags`.
const RF_SOURCE: u8 = 1;
const RF_TARGET: u8 = 2;
const RF_BOTH: u8 = 3;

/// `RelationComparisonResult`.
const RR_SUCCEEDED: u8 = 1;
const RR_FAILED: u8 = 2;
pub(crate) const RR_REPORTS_UNMEASURABLE: u8 = 8;
pub(crate) const RR_REPORTS_UNRELIABLE: u8 = 16;
const RR_COMPLEXITY_OVERFLOW: u8 = 32;
const RR_REPORTS_MASK: u8 = RR_REPORTS_UNMEASURABLE | RR_REPORTS_UNRELIABLE;

/// `VarianceFlags`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct VarianceFlags(u8);

impl VarianceFlags {
    pub(crate) const INVARIANT: Self = Self(0);
    pub(crate) const COVARIANT: Self = Self(1);
    pub(crate) const CONTRAVARIANT: Self = Self(2);
    pub(crate) const BIVARIANT: Self = Self(3);
    pub(crate) const INDEPENDENT: Self = Self(4);
    const VARIANCE_MASK: Self = Self(7);
    pub(crate) const UNMEASURABLE: Self = Self(8);
    pub(crate) const UNRELIABLE: Self = Self(16);
    const ALLOWS_STRUCTURAL_FALLBACK: Self = Self(24);

    fn intersects(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }
}

impl std::ops::BitOrAssign for VarianceFlags {
    fn bitor_assign(&mut self, other: Self) {
        self.0 |= other.0;
    }
}

impl VarianceFlags {
    pub(crate) fn variance(self) -> Self {
        Self(self.0 & Self::VARIANCE_MASK.0)
    }
}

/// `getRelationKey`'s hash, kept as the parts it is made of. A generic
/// reference pair writes its unconstrained type parameters by position, so
/// `Foo<T>` against `Bar<T>` and `Foo<U>` against `Bar<U>` share a key.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub(crate) enum RelationKey {
    Simple(TypeId, TypeId, u8),
    Generic(Box<[u32]>, u8),
}

const KEY_PARAM: u32 = u32::MAX;
const KEY_OPEN: u32 = u32::MAX - 1;
const KEY_CLOSE: u32 = u32::MAX - 2;
const KEY_TYPE: u32 = u32::MAX - 3;
const KEY_COMMA: u32 = u32::MAX - 4;

/// A union's discriminant for large unions (`keyPropertyName` and
/// `constituentMap`): `None` in the map where two constituents share a key.
pub(crate) struct KeyProperty {
    name: String,
    map: FxHashMap<TypeId, Option<TypeId>>,
}

#[derive(Default)]
pub(crate) struct RelationCaches {
    results: [FxHashMap<RelationKey, u8>; 5],
    /// Pairs currently on the call stack of an active `check_type_related_to`
    /// call (per relation). Nested re-entrant comparisons (e.g. constraint
    /// checks inside `instantiate_signature_in_context_of`) observe outer
    /// active pairs as `MAYBE` instead of recursing without bound.
    active: [FxHashSet<RelationKey>; 5],
    /// Nesting depth of re-entrant `check_type_related_to` calls.
    depth: u32,
    enum_relation: FxHashMap<(SymbolId, SymbolId), bool>,
    key_properties: FxHashMap<TypeId, Option<KeyProperty>>,
    single_bases: FxHashMap<TypeId, Option<TypeId>>,
    variances: FxHashMap<SymbolId, Vec<VarianceFlags>>,
    variance_stack: Vec<(SymbolId, Vec<TypeId>)>,
    marker_types: FxHashSet<TypeId>,
    /// `reliabilityFlags`: whether a comparison went through a marker type
    /// where the variance it measures cannot be trusted.
    pub(crate) reliability_flags: u8,
}

/// One comparison's state (`Relater`).
pub(crate) struct Relater {
    relation: Relation,
    maybe_keys: Vec<RelationKey>,
    maybe_set: FxHashSet<RelationKey>,
    source_stack: Vec<TypeId>,
    target_stack: Vec<TypeId>,
    expanding: u8,
    overflow: bool,
    count: i64,
}

pub(crate) type Compare<'c, C> = dyn FnMut(&mut C, TypeId, TypeId) -> Ternary + 'c;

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

    pub(crate) fn compare_types_identical(&mut self, source: TypeId, target: TypeId) -> Ternary {
        if self.is_type_identical_to(source, target) { TRUE } else { FALSE }
    }

    /// `isTypeRelatedTo`.
    pub fn is_type_related_to(&mut self, source: TypeId, target: TypeId, relation: Relation) -> bool {
        let source = if self.is_fresh_literal(source) { self.get_regular_type(source) } else { source };
        let target = if self.is_fresh_literal(target) { self.get_regular_type(target) } else { target };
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
            if sf.intersects(TypeFlags::SINGLETON) {
                return true;
            }
        }
        if sf.intersects(TypeFlags::OBJECT) && tf.intersects(TypeFlags::OBJECT) {
            let (key, _) = self.relation_key(source, target, IS_NONE, relation == Relation::Identity, false);
            if let Some(&r) = self.relation_caches.results[relation.index()].get(&key)
                && r != 0
            {
                return r & RR_SUCCEEDED != 0;
            }
        }
        if sf.intersects(TypeFlags::STRUCTURED_OR_INSTANTIABLE) || tf.intersects(TypeFlags::STRUCTURED_OR_INSTANTIABLE) {
            return self.check_type_related_to(source, target, relation);
        }
        false
    }

    /// `checkTypeRelatedTo`, without an error node.
    fn check_type_related_to(&mut self, source: TypeId, target: TypeId, relation: Relation) -> bool {
        if self.relation_caches.depth >= 50 {
            return true;
        }
        let size = self.relation_caches.results[relation.index()].len() as i64;
        let mut r = Relater {
            relation,
            maybe_keys: Vec::new(),
            maybe_set: FxHashSet::default(),
            source_stack: Vec::new(),
            target_stack: Vec::new(),
            expanding: 0,
            overflow: false,
            count: (16_000_000 - size) / 8,
        };
        self.relation_caches.depth += 1;
        let result = self.is_related_to_ex(&mut r, source, target, RF_BOTH, IS_NONE);
        self.relation_caches.depth -= 1;
        if r.overflow {
            let (key, _) = self.relation_key(source, target, IS_NONE, relation == Relation::Identity, false);
            self.relation_caches.results[relation.index()].insert(key, RR_FAILED | RR_COMPLEXITY_OVERFLOW);
        }
        result != FALSE
    }

    /// `isSimpleTypeRelatedTo`.
    fn is_simple_type_related_to(&mut self, source: TypeId, target: TypeId, relation: Relation) -> bool {
        let s = self.flags(source);
        let t = self.flags(target);
        if t.intersects(TypeFlags::ANY) || s.intersects(TypeFlags::NEVER) || source == self.wildcard {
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
        let same_value = |c: &Self| match (&c.ty(source).data, &c.ty(target).data) {
            (TypeData::Literal { value: a, .. }, TypeData::Literal { value: b, .. }) => a == b,
            _ => false,
        };
        if s.intersects(TypeFlags::STRING_LITERAL)
            && s.intersects(TypeFlags::ENUM_LITERAL)
            && t.intersects(TypeFlags::STRING_LITERAL)
            && !t.intersects(TypeFlags::ENUM_LITERAL)
            && same_value(self)
        {
            return true;
        }
        if s.intersects(TypeFlags::NUMBER_LIKE) && t.intersects(TypeFlags::NUMBER) {
            return true;
        }
        if s.intersects(TypeFlags::NUMBER_LITERAL)
            && s.intersects(TypeFlags::ENUM_LITERAL)
            && t.intersects(TypeFlags::NUMBER_LITERAL)
            && !t.intersects(TypeFlags::ENUM_LITERAL)
            && same_value(self)
        {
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
        if s.intersects(TypeFlags::ENUM | TypeFlags::ENUM_LITERAL)
            && t.intersects(TypeFlags::ENUM | TypeFlags::ENUM_LITERAL)
        {
            let (ss, ts) = (self.ty(source).symbol, self.ty(target).symbol);
            if s.intersects(TypeFlags::ENUM)
                && t.intersects(TypeFlags::ENUM)
                && let (Some(a), Some(b)) = (ss, ts)
                && self.symbols.get(a).name == self.symbols.get(b).name
                && self.is_enum_type_related_to(a, b)
            {
                return true;
            }
            if s.intersects(TypeFlags::ENUM_LITERAL)
                && t.intersects(TypeFlags::ENUM_LITERAL)
                && let (Some(a), Some(b)) = (ss, ts)
            {
                if s.intersects(TypeFlags::UNION) && t.intersects(TypeFlags::UNION) && self.is_enum_type_related_to(a, b) {
                    return true;
                }
                if s.intersects(TypeFlags::LITERAL) && t.intersects(TypeFlags::LITERAL) && same_value(self) && self.is_enum_type_related_to(a, b) {
                    return true;
                }
            }
        }
        if s.intersects(TypeFlags::UNDEFINED) && t.intersects(TypeFlags::UNDEFINED | TypeFlags::VOID) {
            return true;
        }
        if s.intersects(TypeFlags::NULL) && t.intersects(TypeFlags::NULL) {
            return true;
        }
        if s.intersects(TypeFlags::OBJECT)
            && t.intersects(TypeFlags::NON_PRIMITIVE)
            && !(relation == Relation::StrictSubtype
                && self.is_empty_anonymous_object_type(source)
                && !self.object_flags(source).intersects(ObjectFlags::FRESH_LITERAL))
        {
            return true;
        }
        if matches!(relation, Relation::Assignable | Relation::Comparable) {
            if s.intersects(TypeFlags::ANY) {
                return true;
            }
            if s.intersects(TypeFlags::NUMBER)
                && (t.intersects(TypeFlags::ENUM) || (t.intersects(TypeFlags::NUMBER_LITERAL) && t.intersects(TypeFlags::ENUM_LITERAL)))
            {
                return true;
            }
            if s.intersects(TypeFlags::NUMBER_LITERAL)
                && !s.intersects(TypeFlags::ENUM_LITERAL)
                && (t.intersects(TypeFlags::ENUM) || (t.intersects(TypeFlags::NUMBER_LITERAL) && t.intersects(TypeFlags::ENUM_LITERAL) && same_value(self)))
            {
                return true;
            }
            if self.is_unknown_like_union_type(target) {
                return true;
            }
        }
        false
    }

    /// `isEnumTypeRelatedTo`: two enums of one name whose members agree,
    /// a member's value read off its literal type.
    fn is_enum_type_related_to(&mut self, source: SymbolId, target: SymbolId) -> bool {
        let parent = |c: &Self, s: SymbolId| {
            if c.symbols.get(s).flags.intersects(SymbolFlags::ENUM_MEMBER) { c.symbols.get(s).parent.unwrap_or(s) } else { s }
        };
        let (source, target) = (parent(self, source), parent(self, target));
        if source == target {
            return true;
        }
        let (a, b) = (self.symbols.get(source), self.symbols.get(target));
        if a.name != b.name || !a.flags.intersects(SymbolFlags::REGULAR_ENUM) || !b.flags.intersects(SymbolFlags::REGULAR_ENUM) {
            return false;
        }
        if let Some(r) = self.relation_caches.enum_relation.get(&(source, target)) {
            return *r;
        }
        let target_type = self.get_type_of_symbol(target);
        let source_type = self.get_type_of_symbol(source);
        let mut related = true;
        for sp in self.get_properties_of_type(source_type) {
            if !self.symbols.get(sp).flags.intersects(SymbolFlags::ENUM_MEMBER) {
                continue;
            }
            let name = self.symbols.get(sp).name.clone();
            let Some(tp) = self.get_property_of_type(target_type, &name).filter(|p| self.symbols.get(*p).flags.intersects(SymbolFlags::ENUM_MEMBER)) else {
                related = false;
                break;
            };
            let value = |c: &mut Self, p: SymbolId| {
                let t = c.get_type_of_symbol(p);
                match &c.ty(t).data {
                    TypeData::Literal { value, .. } => Some(value.clone()),
                    _ => None,
                }
            };
            let (sv, tv) = (value(self, sp), value(self, tp));
            if sv != tv && matches!((&sv, &tv), (Some(_), Some(_)) | (Some(Literal::Str(_)), None) | (None, Some(Literal::Str(_)))) {
                related = false;
                break;
            }
        }
        self.relation_caches.enum_relation.insert((source, target), related);
        related
    }

    pub(crate) fn is_empty_anonymous_object_type(&mut self, t: TypeId) -> bool {
        self.object_flags(t).intersects(ObjectFlags::ANONYMOUS) && self.is_empty_object_type(t)
    }

    /// `isUnknownLikeUnionType`: `undefined | null | {}` and wider unions
    /// holding all three, which everything is assignable to.
    fn is_unknown_like_union_type(&mut self, t: TypeId) -> bool {
        if !self.flags(t).intersects(TypeFlags::UNION) {
            return false;
        }
        let len = {
            let types = self.ty(t).types();
            if types.len() < 3
                || !self.flags(types[0]).intersects(TypeFlags::UNDEFINED)
                || !self.flags(types[1]).intersects(TypeFlags::NULL)
            {
                return false;
            }
            types.len()
        };
        for i in 2..len {
            let m = self.ty(t).types()[i];
            if self.is_empty_anonymous_object_type(m) {
                return true;
            }
        }
        false
    }

    // ------------------------------------------------------------ keys

    fn relation_key(&mut self, source: TypeId, target: TypeId, is: u8, identity: bool, ignore_constraints: bool) -> (RelationKey, bool) {
        let (source, target) = if identity && source.0 > target.0 { (target, source) } else { (source, target) };
        if self.is_type_reference_with_generic_arguments(source) && self.is_type_reference_with_generic_arguments(target) {
            let mut out = Vec::new();
            let mut params = Vec::new();
            let mut constrained = false;
            self.write_type_reference_key(source, 0, ignore_constraints, &mut out, &mut params, &mut constrained);
            out.push(KEY_COMMA);
            self.write_type_reference_key(target, 0, ignore_constraints, &mut out, &mut params, &mut constrained);
            return (RelationKey::Generic(out.into_boxed_slice(), is), constrained);
        }
        (RelationKey::Simple(source, target, is), false)
    }

    /// `isTypeReferenceWithGenericArguments`, which a deferred reference is
    /// never: asking would read its arguments.
    fn is_type_reference_with_generic_arguments(&self, t: TypeId) -> bool {
        match &self.ty(t).data {
            TypeData::Object(ObjectKind::Reference { node: None, resolved_type_arguments: Some(args), .. }) => {
                args.iter().any(|a| self.flags(*a).intersects(TypeFlags::TYPE_PARAMETER) || self.is_type_reference_with_generic_arguments(*a))
            }
            _ => false,
        }
    }

    fn write_type_reference_key(&mut self, t: TypeId, depth: u32, ignore: bool, out: &mut Vec<u32>, params: &mut Vec<TypeId>, constrained: &mut bool) {
        let TypeData::Object(ObjectKind::Reference { target, resolved_type_arguments: Some(args), .. }) = self.ty(t).data.clone() else { return };
        out.push(target.0);
        for a in args {
            if self.flags(a).intersects(TypeFlags::TYPE_PARAMETER) {
                if ignore || self.constraint_of_type_parameter(a).is_none() {
                    let index = match params.iter().position(|p| *p == a) {
                        Some(i) => i,
                        None => {
                            params.push(a);
                            params.len() - 1
                        }
                    };
                    out.push(KEY_PARAM);
                    out.push(index as u32);
                    continue;
                }
                *constrained = true;
            } else if depth < 4 && self.is_type_reference_with_generic_arguments(a) {
                out.push(KEY_OPEN);
                self.write_type_reference_key(a, depth + 1, ignore, out, params, constrained);
                out.push(KEY_CLOSE);
                continue;
            }
            out.push(KEY_TYPE);
            out.push(a.0);
        }
    }

    // ------------------------------------------------------- isRelatedTo

    fn is_related_to(&mut self, r: &mut Relater, source: TypeId, target: TypeId, rf: u8) -> Ternary {
        self.is_related_to_ex(r, source, target, rf, IS_NONE)
    }

    /// `isRelatedToEx`.
    fn is_related_to_ex(&mut self, r: &mut Relater, original_source: TypeId, original_target: TypeId, rf: u8, is: u8) -> Ternary {
        if original_source == original_target {
            return TRUE;
        }
        let (osf, otf) = (self.flags(original_source), self.flags(original_target));
        if osf.intersects(TypeFlags::OBJECT) && otf.intersects(TypeFlags::PRIMITIVE) {
            if (r.relation == Relation::Comparable
                && !otf.intersects(TypeFlags::NEVER)
                && self.is_simple_type_related_to(original_target, original_source, r.relation))
                || self.is_simple_type_related_to(original_source, original_target, r.relation)
            {
                return TRUE;
            }
            return FALSE;
        }
        let source = self.get_normalized_type(original_source, false);
        let mut target = self.get_normalized_type(original_target, true);
        if source == target {
            return TRUE;
        }
        let sf = self.flags(source);
        if r.relation == Relation::Identity {
            if sf != self.flags(target) {
                return FALSE;
            }
            if sf.intersects(TypeFlags::SINGLETON) {
                return TRUE;
            }
            return self.recursive_type_related_to(r, source, target, IS_NONE, rf);
        }
        if sf.intersects(TypeFlags::TYPE_PARAMETER) && self.constraint_of_type(source) == Some(target) {
            return TRUE;
        }
        if sf.intersects(TypeFlags::DEFINITELY_NON_NULLABLE) && self.flags(target).intersects(TypeFlags::UNION) {
            let candidate = match *self.ty(target).types() {
                [a, b] if self.flags(a).intersects(TypeFlags::NULLABLE) => Some(b),
                [a, b, c] if self.flags(a).intersects(TypeFlags::NULLABLE) && self.flags(b).intersects(TypeFlags::NULLABLE) => Some(c),
                _ => None,
            };
            if let Some(c) = candidate
                && !self.flags(c).intersects(TypeFlags::NULLABLE)
            {
                target = self.get_normalized_type(c, true);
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
            let so = self.object_flags(source);
            let excess = is & IS_TARGET == 0 && so.intersects(ObjectFlags::OBJECT_LITERAL) && so.intersects(ObjectFlags::FRESH_LITERAL);
            if excess && self.has_excess_properties(r, source, target) {
                return FALSE;
            }
            let global_object = self.global_type("Object");
            let common = (r.relation != Relation::Comparable || crate::flow::is_unit_type(self, source))
                && is & IS_TARGET == 0
                && sf.intersects(TypeFlags::PRIMITIVE | TypeFlags::OBJECT | TypeFlags::INTERSECTION)
                && Some(source) != global_object
                && tf.intersects(TypeFlags::OBJECT | TypeFlags::INTERSECTION)
                && self.is_weak_type(target)
                && (!self.get_properties_of_type(source).is_empty() || self.type_has_call_or_construct_signatures(source));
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

    /// `getNormalizedType`.
    pub(crate) fn get_normalized_type(&mut self, t: TypeId, writing: bool) -> TypeId {
        let mut t = t;
        loop {
            let n = if self.is_fresh_literal(t) {
                self.get_regular_type(t)
            } else if self.is_generic_tuple_type(t) {
                self.get_normalized_tuple_type(t, writing)
            } else if let Some(target) = self.reference_target(t) {
                // A deferred reference compares as the reference to the
                // arguments it comes to.
                if self.is_non_deferred_type_reference(t) {
                    self.single_base_for_non_augmenting_subtype(t).unwrap_or(t)
                } else {
                    let args = self.type_arguments(t);
                    self.create_type_reference(target, args)
                }
            } else if self.flags(t).intersects(TypeFlags::UNION_OR_INTERSECTION) {
                self.get_normalized_union_or_intersection_type(t, writing)
            } else if let TypeData::Substitution { base, .. } = self.ty(t).data {
                if writing { base } else { self.substitution_intersection(t) }
            } else if self.flags(t).intersects(TypeFlags::SIMPLIFIABLE) {
                self.get_simplified_type(t, writing)
            } else {
                return t;
            };
            if n == t {
                return n;
            }
            t = n;
        }
    }

    /// `getNormalizedUnionOrIntersectionType`.
    fn get_normalized_union_or_intersection_type(&mut self, t: TypeId, writing: bool) -> TypeId {
        let reduced = self.get_reduced_type(t);
        if reduced != t {
            return reduced;
        }
        if self.flags(t).intersects(TypeFlags::INTERSECTION) && self.should_normalize_intersection(t) {
            let types = self.ty(t).types().to_vec();
            let normalized: Vec<TypeId> = types.iter().map(|u| self.get_normalized_type(*u, writing)).collect();
            if normalized != types {
                return self.get_intersection_type(&normalized, None);
            }
        }
        t
    }

    /// `shouldNormalizeIntersection`.
    fn should_normalize_intersection(&mut self, t: TypeId) -> bool {
        let mut instantiable = false;
        let mut nullable_or_empty = false;
        let len = self.ty(t).types().len();
        for i in 0..len {
            let m = self.ty(t).types()[i];
            instantiable = instantiable || self.flags(m).intersects(TypeFlags::INSTANTIABLE);
            nullable_or_empty = nullable_or_empty || self.flags(m).intersects(TypeFlags::NULLABLE) || self.is_empty_anonymous_object_type(m);
            if instantiable && nullable_or_empty {
                return true;
            }
        }
        false
    }

    /// `getNormalizedTupleType`: simplifiable elements simplified.
    fn get_normalized_tuple_type(&mut self, t: TypeId, writing: bool) -> TypeId {
        let elements = self.element_types(t);
        let normalized: Vec<TypeId> =
            elements.iter().map(|e| if self.flags(*e).intersects(TypeFlags::SIMPLIFIABLE) { self.get_simplified_type(*e, writing) } else { *e }).collect();
        if normalized == elements {
            return t;
        }
        let Some(target) = self.reference_target(t) else { return t };
        let TypeData::Object(ObjectKind::TupleTarget { element_flags, readonly, labels, .. }) = self.ty(target).data.clone() else { return t };
        self.create_tuple_type(normalized, element_flags, readonly, labels)
    }

    /// `getSingleBaseForNonAugmentingSubtype`: an interface or class that
    /// declares nothing of its own over its one base compares as that base.
    fn single_base_for_non_augmenting_subtype(&mut self, t: TypeId) -> Option<TypeId> {
        let target = self.reference_target(t)?;
        if !self.object_flags(target).intersects(ObjectFlags::CLASS_OR_INTERFACE) {
            return None;
        }
        if let Some(b) = self.relation_caches.single_bases.get(&t) {
            return *b;
        }
        let result = self.compute_single_base(t, target);
        self.relation_caches.single_bases.insert(t, result);
        result
    }

    fn compute_single_base(&mut self, t: TypeId, target: TypeId) -> Option<TypeId> {
        let sym = self.ty(target).symbol?;
        if self.object_flags(target).intersects(ObjectFlags::CLASS) {
            let simple = self.symbols.get(sym).declarations.iter().all(|d| match self.kind(*d) {
                oxc_ast::AstKind::Class(c) => c.heritage.as_ref().is_none_or(|h| {
                    matches!(h.expression.without_parentheses(), oxc_ast::ast::Expression::Identifier(_) | oxc_ast::ast::Expression::StaticMemberExpression(_))
                }),
                _ => true,
            });
            if !simple {
                return None;
            }
        }
        let bases = self.get_base_types(target);
        if bases.len() != 1 {
            return None;
        }
        if self.symbols.get(sym).members.as_ref().is_some_and(|m| !m.is_empty()) {
            return None;
        }
        let params = self.interface_type_parameters(target);
        let args = self.type_arguments(t);
        let mut base = bases[0];
        if !params.is_empty() {
            let m = self.mapper(Mapper::Array { sources: params.clone(), targets: args[..params.len().min(args.len())].to_vec() });
            base = self.instantiate_type(base, Some(m));
        }
        if args.len() > params.len() {
            base = self.get_type_with_this_argument(base, args.last().copied());
        }
        Some(base)
    }

    /// `getTypeWithThisArgument`.
    pub(crate) fn get_type_with_this_argument(&mut self, t: TypeId, this_argument: Option<TypeId>) -> TypeId {
        // A class or interface's own declared type, which tsc's `InterfaceType`
        // is a reference to itself for, with its own parameters as the
        // arguments: `D extends S` written inside `S` is that type, and
        // without its `this` the constraint `M` was checked against had a
        // `this` that no subclass satisfies.
        if let TypeData::Object(ObjectKind::Interface { outer_type_parameters, local_type_parameters, this_type, .. }) = &self.ty(t).data {
            let Some(this) = this_argument.or(*this_type) else { return t };
            let mut args = outer_type_parameters.clone();
            args.extend(local_type_parameters.iter().copied());
            args.push(this);
            return self.create_type_reference(t, args);
        }
        if let Some(target) = self.reference_target(t) {
            let args = self.type_arguments(t);
            if matches!(self.ty(target).data, TypeData::Object(ObjectKind::Interface { this_type: Some(_), .. }))
                && self.interface_type_parameters(target).len() == args.len()
            {
                let this = match this_argument {
                    Some(a) => a,
                    None => match self.ty(target).data {
                        TypeData::Object(ObjectKind::Interface { this_type: Some(x), .. }) => x,
                        _ => return t,
                    },
                };
                let mut args = args;
                args.push(this);
                return self.create_type_reference(target, args);
            }
            return t;
        }
        if self.flags(t).intersects(TypeFlags::INTERSECTION) {
            let types = self.ty(t).types().to_vec();
            let mapped: Vec<TypeId> = types.iter().map(|m| self.get_type_with_this_argument(*m, this_argument)).collect();
            if mapped == types {
                return t;
            }
            return self.get_intersection_type(&mapped, None);
        }
        t
    }

    // ----------------------------------------------- weak and excess checks

    /// `isWeakType`.
    fn is_weak_type(&mut self, t: TypeId) -> bool {
        if self.flags(t).intersects(TypeFlags::OBJECT) {
            let r = self.resolve_structured_type_members(t);
            return r.call_signatures.is_empty()
                && r.construct_signatures.is_empty()
                && r.index_infos.is_empty()
                && !r.properties.is_empty()
                && r.properties.iter().all(|p| self.symbols.get(*p).flags.intersects(SymbolFlags::OPTIONAL));
        }
        if let TypeData::Substitution { base, .. } = self.ty(t).data {
            return self.is_weak_type(base);
        }
        if self.flags(t).intersects(TypeFlags::INTERSECTION) {
            let len = self.ty(t).types().len();
            for i in 0..len {
                let m = self.ty(t).types()[i];
                if !self.is_weak_type(m) {
                    return false;
                }
            }
            return true;
        }
        false
    }

    fn has_common_properties(&mut self, source: TypeId, target: TypeId) -> bool {
        for p in self.get_properties_of_type(source) {
            let name = self.symbols.get(p).name.clone();
            if self.is_known_property(target, &name) {
                return true;
            }
        }
        false
    }

    /// `isKnownProperty`: declared in an object type, or covered by an
    /// index signature, in any constituent of an excess-checked union or
    /// intersection.
    fn is_known_property(&mut self, target: TypeId, name: &str) -> bool {
        let tf = self.flags(target);
        if tf.intersects(TypeFlags::OBJECT)
            && (self.get_property_of_object_type(target, name).is_some() || self.applicable_index_info_for_name(target, name).is_some())
        {
            return true;
        }
        if let TypeData::Substitution { base, .. } = self.ty(target).data {
            return self.is_known_property(base, name);
        }
        if tf.intersects(TypeFlags::UNION_OR_INTERSECTION) && self.is_excess_property_check_target(target) {
            let len = self.ty(target).types().len();
            for i in 0..len {
                let t = self.ty(target).types()[i];
                if self.is_known_property(t, name) {
                    return true;
                }
            }
        }
        false
    }

    /// `isExcessPropertyCheckTarget`.
    fn is_excess_property_check_target(&self, t: TypeId) -> bool {
        let f = self.flags(t);
        (f.intersects(TypeFlags::OBJECT) && !self.object_flags(t).intersects(ObjectFlags::OBJECT_LITERAL_PATTERN_WITH_COMPUTED_PROPERTIES))
            || f.intersects(TypeFlags::NON_PRIMITIVE)
            || matches!(self.ty(t).data, TypeData::Substitution { base, .. } if self.is_excess_property_check_target(base))
            || (f.intersects(TypeFlags::UNION) && self.ty(t).types().iter().any(|m| self.is_excess_property_check_target(*m)))
            || (f.intersects(TypeFlags::INTERSECTION) && self.ty(t).types().iter().all(|m| self.is_excess_property_check_target(*m)))
    }

    /// `hasExcessProperties`.
    fn has_excess_properties(&mut self, r: &mut Relater, source: TypeId, target: TypeId) -> bool {
        if !self.is_excess_property_check_target(target) {
            return false;
        }
        if matches!(r.relation, Relation::Assignable | Relation::Comparable) {
            let subset = match self.global_type("Object") {
                Some(o) => self.is_type_subset_of(o, target),
                None => false,
            };
            if subset || self.is_empty_object_type(target) {
                return false;
            }
        }
        let mut reduced = target;
        let mut check_types = None;
        if self.flags(target).intersects(TypeFlags::UNION) {
            reduced = match self.find_matching_discriminant_type(source, target, &mut |c: &mut Self, s, t| c.is_related_to(r, s, t, RF_BOTH)) {
                Some(t) => t,
                None => self.filter_primitives_if_contains_non_primitive(target),
            };
            check_types = Some(self.distributed(reduced));
        }
        let container = self.ty(source).symbol;
        for prop in self.get_properties_of_type(source) {
            if !self.should_check_as_excess_property(prop, container) {
                continue;
            }
            let name = self.symbols.get(prop).name.clone();
            if !self.is_known_property(reduced, &name) {
                return true;
            }
            if let Some(types) = &check_types {
                let pt = self.get_type_of_symbol(prop);
                let parts: Vec<TypeId> = types.iter().map(|t| self.get_type_of_property_in_type(*t, &name)).collect();
                let tt = self.get_union_type(&parts);
                if self.is_related_to(r, pt, tt, RF_BOTH) == FALSE {
                    return true;
                }
            }
        }
        false
    }

    /// `shouldCheckAsExcessProperty`: declared in the literal itself.
    fn should_check_as_excess_property(&self, prop: SymbolId, container: Option<SymbolId>) -> bool {
        let Some(container) = container else { return false };
        let (Some(pd), Some(cd)) = (self.symbols.get(prop).value_declaration, self.symbols.get(container).value_declaration) else { return false };
        pd.file == cd.file && self.sem(pd.file).nodes().parent_id(pd.node) == cd.node
    }

    /// `getRegularTypeOfObjectLiteral`: a fresh object literal's type
    /// without its freshness, nested object literals' too.
    pub(crate) fn regular_object_literal(&mut self, t: TypeId) -> TypeId {
        if !(self.object_flags(t).intersects(ObjectFlags::OBJECT_LITERAL) && self.object_flags(t).intersects(ObjectFlags::FRESH_LITERAL)) {
            return t;
        }
        if let Some(r) = self.regular_literals.get(&t) {
            return *r;
        }
        let mut resolved = self.resolve_structured_type_members(t);
        let rm = Rc::make_mut(&mut resolved);
        let mut changed = false;
        for p in &mut rm.properties {
            let pt = self.get_type_of_symbol(*p);
            let regular = self.regular_object_literal(pt);
            if regular != pt {
                *p = self.create_symbol_with_type(*p, regular);
                changed = true;
            }
        }
        if changed {
            rm.property_map = Resolved::build_property_map(&rm.properties, &self.symbols);
        }
        let mut copy = self.ty(t).clone();
        copy.object_flags = copy.object_flags.without(ObjectFlags::FRESH_LITERAL);
        let id = self.add(copy);
        self.resolved.insert(id, resolved);
        self.regular_literals.insert(t, id);
        id
    }

    /// `filterPrimitivesIfContainsNonPrimitive`.
    fn filter_primitives_if_contains_non_primitive(&mut self, t: TypeId) -> TypeId {
        if self.maybe_type_of_kind(t, TypeFlags::NON_PRIMITIVE) {
            let result = self.filter_type(t, |c, x| !c.flags(x).intersects(TypeFlags::PRIMITIVE));
            if !self.flags(result).intersects(TypeFlags::NEVER) {
                return result;
            }
        }
        t
    }

    /// `Distributed`: a union's constituents, or the type alone.
    pub(crate) fn distributed(&self, t: TypeId) -> Vec<TypeId> {
        if self.flags(t).intersects(TypeFlags::UNION) { self.ty(t).types().to_vec() } else { vec![t] }
    }

    // ------------------------------------------------------ discriminants

    /// `findMatchingDiscriminantType`.
    pub(crate) fn find_matching_discriminant_type(&mut self, source: TypeId, target: TypeId, compare: &mut Compare<'_, Self>) -> Option<TypeId> {
        if !self.flags(target).intersects(TypeFlags::UNION) || !self.flags(source).intersects(TypeFlags::INTERSECTION | TypeFlags::OBJECT) {
            return None;
        }
        if let Some(m) = self.get_matching_union_constituent_for_type(target, source) {
            return Some(m);
        }
        let props = self.get_properties_of_type(source);
        let discriminants = self.find_discriminant_properties(&props, target);
        if !discriminants.is_empty() {
            let discriminated = self.discriminate_type_by_discriminable_items(target, &discriminants, compare);
            if discriminated != target {
                return Some(discriminated);
            }
        }
        None
    }

    /// `findDiscriminantProperties`.
    fn find_discriminant_properties(&mut self, props: &[SymbolId], target: TypeId) -> Vec<SymbolId> {
        let mut out = Vec::new();
        for p in props {
            let name = self.symbols.get(*p).name.clone();
            if self.is_discriminant_property(target, &name) {
                out.push(*p);
            }
        }
        out
    }

    /// `discriminateTypeByDiscriminableItems` with a `TypeDiscriminator`.
    fn discriminate_type_by_discriminable_items(&mut self, target: TypeId, props: &[SymbolId], compare: &mut Compare<'_, Self>) -> TypeId {
        let types = self.ty(target).types().to_vec();
        let mut include: Vec<Ternary> = Vec::with_capacity(types.len());
        for t in &types {
            let reduced = self.get_reduced_type(*t);
            include.push(if !self.flags(*t).intersects(TypeFlags::PRIMITIVE) && !self.flags(reduced).intersects(TypeFlags::NEVER) { TRUE } else { FALSE });
        }
        for p in props {
            let name = self.symbols.get(*p).name.clone();
            let mut matched = false;
            for (i, t) in types.iter().enumerate() {
                if include[i] == FALSE {
                    continue;
                }
                if let Some(target_type) = self.get_type_of_property_or_index_signature_of_type(*t, &name) {
                    let prop_type = self.get_type_of_symbol(*p);
                    let mut matches = false;
                    for s in self.distributed(prop_type) {
                        if compare(self, s, target_type) != FALSE {
                            matches = true;
                            break;
                        }
                    }
                    if matches {
                        matched = true;
                    } else {
                        include[i] = MAYBE;
                    }
                }
            }
            for v in &mut include {
                if *v == MAYBE {
                    *v = if matched { FALSE } else { TRUE };
                }
            }
        }
        if include.contains(&FALSE) {
            let filtered: Vec<TypeId> = types.iter().zip(&include).filter(|(_, v)| **v == TRUE).map(|(t, _)| *t).collect();
            let result = self.get_union_type_ex(&filtered, crate::checker::UnionReduction::None, None, None);
            if !self.flags(result).intersects(TypeFlags::NEVER) {
                return result;
            }
        }
        target
    }

    /// `getMatchingUnionConstituentForType`.
    pub(crate) fn get_matching_union_constituent_for_type(&mut self, union: TypeId, t: TypeId) -> Option<TypeId> {
        let name = self.get_key_property_name(union)?;
        let prop_type = self.get_type_of_property_of_type(t, &name)?;
        self.get_constituent_type_for_key_type(union, prop_type)
    }

    /// `getKeyPropertyName`: for a union of ten or more object types, a
    /// property whose literal types tell the constituents apart.
    pub(crate) fn get_key_property_name(&mut self, t: TypeId) -> Option<String> {
        if !self.relation_caches.key_properties.contains_key(&t) {
            let computed = self.compute_key_property_name_and_map(t);
            self.relation_caches.key_properties.insert(t, computed);
        }
        self.relation_caches.key_properties.get(&t).and_then(|k| k.as_ref()).map(|k| k.name.clone())
    }

    /// `getConstituentTypeForKeyType`.
    pub(crate) fn get_constituent_type_for_key_type(&mut self, t: TypeId, key: TypeId) -> Option<TypeId> {
        let key = self.get_regular_type(key);
        self.relation_caches.key_properties.get(&t)?.as_ref()?.map.get(&key).copied().flatten()
    }

    fn compute_key_property_name_and_map(&mut self, t: TypeId) -> Option<KeyProperty> {
        let types = self.ty(t).types().to_vec();
        let object_like = |c: &Self, x: TypeId| c.flags(x).intersects(TypeFlags::OBJECT | TypeFlags::INSTANTIABLE_NON_PRIMITIVE);
        if types.len() < 10 || self.object_flags(t).intersects(ObjectFlags::PRIMITIVE_UNION) || types.iter().filter(|x| object_like(self, **x)).count() < 10 {
            return None;
        }
        let name = self.key_property_candidate_name(&types)?;
        let map = self.map_types_by_key_property(&types, &name)?;
        Some(KeyProperty { name, map })
    }

    fn key_property_candidate_name(&mut self, types: &[TypeId]) -> Option<String> {
        for t in types {
            if self.flags(*t).intersects(TypeFlags::OBJECT | TypeFlags::INSTANTIABLE_NON_PRIMITIVE) {
                for p in self.get_properties_of_type(*t) {
                    let pt = self.get_type_of_symbol(p);
                    if crate::flow::is_unit_type(self, pt) {
                        return Some(self.symbols.get(p).name.clone());
                    }
                }
            }
        }
        None
    }

    /// `mapTypesByKeyProperty`.
    fn map_types_by_key_property(&mut self, types: &[TypeId], name: &str) -> Option<FxHashMap<TypeId, Option<TypeId>>> {
        let mut map: FxHashMap<TypeId, Option<TypeId>> = FxHashMap::default();
        let mut count = 0;
        for t in types {
            if !self.flags(*t).intersects(TypeFlags::OBJECT | TypeFlags::INTERSECTION | TypeFlags::INSTANTIABLE_NON_PRIMITIVE) {
                continue;
            }
            let discriminant = self.get_type_of_property_of_type(*t, name)?;
            if !crate::flow::is_literal_type(self, discriminant) {
                return None;
            }
            let mut duplicate = false;
            for d in self.distributed(discriminant) {
                let key = self.get_regular_type(d);
                match map.get(&key) {
                    None => {
                        map.insert(key, Some(*t));
                    }
                    Some(Some(_)) => {
                        map.insert(key, None);
                        duplicate = true;
                    }
                    Some(None) => {}
                }
            }
            if !duplicate {
                count += 1;
            }
        }
        (count >= 10 && count * 2 >= types.len()).then_some(map)
    }

    // ------------------------------------------- unions and intersections

    /// `unionOrIntersectionRelatedTo`.
    fn union_or_intersection_related_to(&mut self, r: &mut Relater, source: TypeId, target: TypeId, is: u8) -> Ternary {
        let (sf, tf) = (self.flags(source), self.flags(target));
        if sf.intersects(TypeFlags::UNION) {
            if tf.intersects(TypeFlags::UNION) {
                if let TypeData::Union { origin: Some(o), .. } = self.ty(source).data
                    && self.flags(o).intersects(TypeFlags::INTERSECTION)
                    && self.ty(target).alias.is_some()
                    && self.ty(o).types().contains(&target)
                {
                    return TRUE;
                }
                if let TypeData::Union { origin: Some(o), .. } = self.ty(target).data
                    && self.flags(o).intersects(TypeFlags::UNION)
                    && self.ty(source).alias.is_some()
                    && self.ty(o).types().contains(&source)
                {
                    return TRUE;
                }
            }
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
        if r.relation == Relation::Comparable && tf.intersects(TypeFlags::PRIMITIVE) {
            let types = self.ty(source).types().to_vec();
            let constraints: Vec<TypeId> = types
                .iter()
                .map(|t| if self.flags(*t).intersects(TypeFlags::INSTANTIABLE) { self.base_constraint_of_type(*t).unwrap_or(self.unknown) } else { *t })
                .collect();
            if constraints != types {
                let s = self.get_intersection_type(&constraints, None);
                if self.flags(s).intersects(TypeFlags::NEVER) {
                    return FALSE;
                }
                if !self.flags(s).intersects(TypeFlags::INTERSECTION) {
                    let result = self.is_related_to(r, s, target, RF_SOURCE);
                    if result != FALSE {
                        return result;
                    }
                    return self.is_related_to(r, target, s, RF_SOURCE);
                }
            }
        }
        self.some_type_related_to_type(r, source, target, IS_SOURCE)
    }

    fn some_type_related_to_type(&mut self, r: &mut Relater, source: TypeId, target: TypeId, is: u8) -> Ternary {
        let len = {
            let types = self.ty(source).types();
            if self.flags(source).intersects(TypeFlags::UNION) && self.sorted_types_contains(types, target) {
                return TRUE;
            }
            types.len()
        };
        for i in 0..len {
            let t = self.ty(source).types()[i];
            let related = self.is_related_to_ex(r, t, target, RF_SOURCE, is);
            if related != FALSE {
                return related;
            }
        }
        FALSE
    }

    fn each_type_related_to_type(&mut self, r: &mut Relater, source: TypeId, target: TypeId, is: u8) -> Ternary {
        let mut result = TRUE;
        let len = self.ty(source).types().len();
        let stripped = self.undefined_stripped_target_if_needed(source, target);
        let stripped_len = if self.flags(stripped).intersects(TypeFlags::UNION) {
            self.ty(stripped).types().len()
        } else {
            0
        };
        let try_stripped = stripped_len > 0 && len >= stripped_len && len.is_multiple_of(stripped_len);
        for i in 0..len {
            let t = self.ty(source).types()[i];
            if try_stripped {
                let st = self.ty(stripped).types()[i % stripped_len];
                let related = self.is_related_to_ex(r, t, st, RF_BOTH, is);
                if related != FALSE {
                    result &= related;
                    continue;
                }
            }
            let related = self.is_related_to_ex(r, t, target, RF_SOURCE, is);
            if related == FALSE {
                return FALSE;
            }
            result &= related;
        }
        result
    }

    /// `getUndefinedStrippedTargetIfNeeded`.
    fn undefined_stripped_target_if_needed(&mut self, source: TypeId, target: TypeId) -> TypeId {
        if self.flags(source).intersects(TypeFlags::UNION)
            && self.flags(target).intersects(TypeFlags::UNION)
            && !self.flags(self.ty(source).types()[0]).intersects(TypeFlags::UNDEFINED)
            && self.flags(self.ty(target).types()[0]).intersects(TypeFlags::UNDEFINED)
        {
            return self.filter_type(target, |c, x| !c.flags(x).intersects(TypeFlags::UNDEFINED));
        }
        target
    }

    fn type_related_to_some_type(&mut self, r: &mut Relater, source: TypeId, target: TypeId, is: u8) -> Ternary {
        if self.flags(target).intersects(TypeFlags::UNION) {
            if self.sorted_types_contains(self.ty(target).types(), source) {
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
                let targets = self.ty(target).types();
                return if primitive.is_some_and(|p| self.sorted_types_contains(targets, p))
                    || self.sorted_types_contains(targets, alternate)
                {
                    TRUE
                } else {
                    FALSE
                };
            }
            if let Some(m) = self.get_matching_union_constituent_for_type(target, source) {
                let related = self.is_related_to_ex(r, source, m, RF_TARGET, is);
                if related != FALSE {
                    return related;
                }
            }
        }
        let len = self.ty(target).types().len();
        for i in 0..len {
            let t = self.ty(target).types()[i];
            let related = self.is_related_to_ex(r, source, t, RF_TARGET, is);
            if related != FALSE {
                return related;
            }
        }
        FALSE
    }

    fn type_related_to_each_type(&mut self, r: &mut Relater, source: TypeId, target: TypeId, is: u8) -> Ternary {
        let mut result = TRUE;
        let len = self.ty(target).types().len();
        for i in 0..len {
            let t = self.ty(target).types()[i];
            let related = self.is_related_to_ex(r, source, t, RF_TARGET, is);
            if related == FALSE {
                return FALSE;
            }
            result &= related;
        }
        result
    }

    fn each_type_related_to_some_type(&mut self, r: &mut Relater, source: TypeId, target: TypeId) -> Ternary {
        let mut result = TRUE;
        let len = self.ty(source).types().len();
        for i in 0..len {
            let t = self.ty(source).types()[i];
            let related = self.type_related_to_some_type(r, t, target, IS_NONE);
            if related == FALSE {
                return FALSE;
            }
            result &= related;
        }
        result
    }

    // ------------------------------------------------- recursion and cache

    /// `recursiveTypeRelatedTo`.
    fn recursive_type_related_to(&mut self, r: &mut Relater, source: TypeId, target: TypeId, is: u8, rf: u8) -> Ternary {
        if r.overflow {
            return FALSE;
        }
        let (id, constrained) = self.relation_key(source, target, is, r.relation == Relation::Identity, false);
        if let Some(&entry) = self.relation_caches.results[r.relation.index()].get(&id)
            && entry != 0
        {
            self.relation_caches.reliability_flags |= entry & RR_REPORTS_MASK;
            return if entry & RR_SUCCEEDED != 0 { TRUE } else { FALSE };
        }
        if r.count <= 0 {
            r.overflow = true;
            return FALSE;
        }
        if r.maybe_set.contains(&id) || self.relation_caches.active[r.relation.index()].contains(&id) {
            return MAYBE;
        }
        if constrained {
            let (broadest, _) = self.relation_key(source, target, is, r.relation == Relation::Identity, true);
            if r.maybe_set.contains(&broadest) || self.relation_caches.active[r.relation.index()].contains(&broadest) {
                return MAYBE;
            }
        }
        if r.source_stack.len() == 100 || r.target_stack.len() == 100 {
            return MAYBE;
        }
        let maybe_start = r.maybe_keys.len();
        r.maybe_keys.push(id.clone());
        r.maybe_set.insert(id.clone());
        let inserted_active = self.relation_caches.active[r.relation.index()].insert(id.clone());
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
        let save_reliability = self.relation_caches.reliability_flags;
        self.relation_caches.reliability_flags = 0;
        let result = if r.expanding == 3 { MAYBE } else { self.structured_type_related_to(r, source, target, is) };
        let propagating = self.relation_caches.reliability_flags;
        self.relation_caches.reliability_flags |= save_reliability;
        if inserted_active {
            self.relation_caches.active[r.relation.index()].remove(&id);
        }
        if rf & RF_SOURCE != 0 {
            r.source_stack.pop();
        }
        if rf & RF_TARGET != 0 {
            r.target_stack.pop();
        }
        r.expanding = save_expanding;
        if result != FALSE {
            if result == TRUE
                || (r.source_stack.is_empty() && r.target_stack.is_empty() && self.relation_caches.depth == 1)
            {
                self.reset_maybe_stack(r, maybe_start, propagating, result == TRUE || result == MAYBE);
            }
        } else {
            self.relation_caches.results[r.relation.index()].insert(id, RR_FAILED | propagating);
            r.count -= 1;
            self.reset_maybe_stack(r, maybe_start, propagating, false);
        }
        result
    }

    fn reset_maybe_stack(&mut self, r: &mut Relater, start: usize, propagating: u8, succeeded: bool) {
        for k in r.maybe_keys.drain(start..) {
            r.maybe_set.remove(&k);
            if succeeded {
                self.relation_caches.results[r.relation.index()].insert(k, RR_SUCCEEDED | propagating);
                r.count -= 1;
            }
        }
    }

    // ------------------------------------------------- structured relation

    /// `structuredTypeRelatedTo`.
    fn structured_type_related_to(&mut self, r: &mut Relater, source: TypeId, target: TypeId, is: u8) -> Ternary {
        let mut result = self.structured_type_related_to_worker(r, source, target, is);
        if r.relation == Relation::Identity {
            return result;
        }
        let (sf, tf) = (self.flags(source), self.flags(target));
        if result == FALSE && (sf.intersects(TypeFlags::INTERSECTION) || (sf.intersects(TypeFlags::TYPE_PARAMETER) && tf.intersects(TypeFlags::UNION))) {
            let source_types = if sf.intersects(TypeFlags::INTERSECTION) { self.ty(source).types().to_vec() } else { vec![source] };
            if let Some(constraint) = self.effective_constraint_of_intersection(&source_types, tf.intersects(TypeFlags::UNION))
                && self.distributed(constraint).into_iter().all(|c| c != source)
            {
                result = self.is_related_to_ex(r, constraint, target, RF_SOURCE, is);
            }
        }
        if result != FALSE
            && is & IS_TARGET == 0
            && tf.intersects(TypeFlags::INTERSECTION)
            && !self.is_generic_object_type(target)
            && sf.intersects(TypeFlags::OBJECT | TypeFlags::INTERSECTION)
        {
            result &= self.properties_related_to(r, source, target, &[], false, IS_NONE);
            let so = self.object_flags(source);
            if result != FALSE && so.intersects(ObjectFlags::OBJECT_LITERAL) && so.intersects(ObjectFlags::FRESH_LITERAL) {
                result &= self.index_signatures_related_to(r, source, target, false, IS_NONE);
            }
        } else if result != FALSE
            && self.is_non_generic_object_type(target)
            && !self.is_array_or_tuple_type(target)
            && self.is_source_intersection_needing_extra_check(source, target)
        {
            result &= self.properties_related_to(r, source, target, &[], true, is);
        }
        result
    }

    /// `isNonGenericObjectType`.
    pub(crate) fn is_non_generic_object_type(&mut self, t: TypeId) -> bool {
        self.flags(t).intersects(TypeFlags::OBJECT) && !self.is_generic_mapped_type(t)
    }

    /// `isSourceIntersectionNeedingExtraCheck`.
    fn is_source_intersection_needing_extra_check(&mut self, source: TypeId, target: TypeId) -> bool {
        if !self.flags(source).intersects(TypeFlags::INTERSECTION) {
            return false;
        }
        let a = self.apparent_type(source);
        self.flags(a).intersects(TypeFlags::STRUCTURED_TYPE)
            && !self.ty(source).types().iter().any(|t| *t == target || self.object_flags(*t).intersects(ObjectFlags::NON_INFERRABLE_TYPE))
    }

    /// `getEffectiveConstraintOfIntersection`.
    fn effective_constraint_of_intersection(&mut self, types: &[TypeId], target_is_union: bool) -> Option<TypeId> {
        let mut constraints = Vec::new();
        let mut disjoint = false;
        for &t in types {
            if self.flags(t).intersects(TypeFlags::INSTANTIABLE) {
                let mut constraint = self.constraint_of_type(t);
                while let Some(c) = constraint
                    && self.flags(c).intersects(TypeFlags::TYPE_PARAMETER | TypeFlags::INDEX | TypeFlags::CONDITIONAL)
                {
                    constraint = self.constraint_of_type(c);
                }
                if let Some(c) = constraint {
                    constraints.push(c);
                    if target_is_union {
                        constraints.push(t);
                    }
                }
            } else if self.flags(t).intersects(TypeFlags::DISJOINT_DOMAINS) || self.is_empty_anonymous_object_type(t) {
                disjoint = true;
            }
        }
        if constraints.is_empty() || !(target_is_union || disjoint) {
            return None;
        }
        if disjoint {
            for &t in types {
                if self.flags(t).intersects(TypeFlags::DISJOINT_DOMAINS) || self.is_empty_anonymous_object_type(t) {
                    constraints.push(t);
                }
            }
        }
        let i = self.get_intersection_type_ex(&constraints, true, None);
        Some(self.get_normalized_type(i, false))
    }

    /// `relateVariances`: `Some` where the answer is final, `None` where a
    /// structural comparison follows.
    fn relate_variances(
        &mut self,
        r: &mut Relater,
        sources: &[TypeId],
        targets: &[TypeId],
        variances: &[VarianceFlags],
        is: u8,
        variance_failed: &mut bool,
    ) -> Option<Ternary> {
        let result = self.type_arguments_related_to(r, sources, targets, variances, is);
        if result != FALSE {
            return Some(result);
        }
        if variances.iter().any(|v| v.intersects(VarianceFlags::ALLOWS_STRUCTURAL_FALLBACK)) {
            return None;
        }
        let allow_structural_fallback = self.has_covariant_void_argument(targets, variances);
        *variance_failed = !allow_structural_fallback;
        if !variances.is_empty() && !allow_structural_fallback {
            return Some(FALSE);
        }
        None
    }

    /// `hasCovariantVoidArgument`.
    fn has_covariant_void_argument(&self, args: &[TypeId], variances: &[VarianceFlags]) -> bool {
        variances
            .iter()
            .enumerate()
            .any(|(i, v)| v.variance() == VarianceFlags::COVARIANT && args.get(i).is_some_and(|a| self.flags(*a).intersects(TypeFlags::VOID)))
    }

    /// `structuredTypeRelatedToWorker`.
    fn structured_type_related_to_worker(&mut self, r: &mut Relater, source: TypeId, target: TypeId, is: u8) -> Ternary {
        let mut variance_failed = false;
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
                (TypeData::Index { target: a }, TypeData::Index { target: b }) => return self.is_related_to(r, a, b, RF_BOTH),
                (TypeData::IndexedAccess { object: so, index: si, .. }, TypeData::IndexedAccess { object: to, index: ti, .. }) => {
                    let mut result = self.is_related_to(r, so, to, RF_BOTH);
                    if result != FALSE {
                        result &= self.is_related_to(r, si, ti, RF_BOTH);
                        if result != FALSE {
                            return result;
                        }
                    }
                }
                (TypeData::Conditional { root: sr, check: sc, extends: se, .. }, TypeData::Conditional { root: tr, check: tc, extends: te, .. }) => {
                    if self.generic.roots[sr as usize].is_distributive == self.generic.roots[tr as usize].is_distributive {
                        let mut result = self.is_related_to(r, sc, tc, RF_BOTH);
                        if result != FALSE {
                            result &= self.is_related_to(r, se, te, RF_BOTH);
                        }
                        if result != FALSE {
                            let (a, b) = (self.true_type_from_conditional_type(source), self.true_type_from_conditional_type(target));
                            result &= self.is_related_to(r, a, b, RF_BOTH);
                        }
                        if result != FALSE {
                            let (a, b) = (self.false_type_from_conditional_type(source), self.false_type_from_conditional_type(target));
                            result &= self.is_related_to(r, a, b, RF_BOTH);
                        }
                        if result != FALSE {
                            return result;
                        }
                    }
                }
                (TypeData::Substitution { base: sb, constraint: sc }, TypeData::Substitution { base: tb, constraint: tc }) => {
                    let mut result = self.is_related_to(r, sb, tb, RF_BOTH);
                    if result != FALSE {
                        result &= self.is_related_to(r, sc, tc, RF_BOTH);
                        if result != FALSE {
                            return result;
                        }
                    }
                }
                (TypeData::TemplateLiteral { texts: st, types: sts }, TypeData::TemplateLiteral { texts: tt, types: tts }) => {
                    if st == tt {
                        let mut result = TRUE;
                        for (a, b) in sts.iter().zip(&tts) {
                            result &= self.is_related_to(r, *a, *b, RF_BOTH);
                            if result == FALSE {
                                return result;
                            }
                        }
                        return result;
                    }
                }
                (TypeData::StringMapping { symbol: ss, target: st }, TypeData::StringMapping { symbol: ts, target: tt }) if ss == ts => {
                    return self.is_related_to(r, st, tt, RF_BOTH);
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
        // Instantiations of one alias compare by their arguments, for object
        // and conditional types only, whose aliases are predictable.
        if sf.intersects(TypeFlags::OBJECT | TypeFlags::CONDITIONAL)
            && let (Some(sa), Some(ta)) = (self.ty(source).alias.clone(), self.ty(target).alias.clone())
            && !sa.args.is_empty()
            && sa.symbol == ta.symbol
            && !(self.relation_caches.marker_types.contains(&source) || self.relation_caches.marker_types.contains(&target))
        {
            let variances = self.get_alias_variances(sa.symbol);
            if variances.is_empty() {
                return UNKNOWN;
            }
            let params = self.links(sa.symbol).type_parameters.clone();
            let sources = self.fill_missing_type_arguments(&params, sa.args);
            let targets = self.fill_missing_type_arguments(&params, ta.args);
            if let Some(result) = self.relate_variances(r, &sources, &targets, &variances, is, &mut variance_failed) {
                return result;
            }
        }
        if self.is_single_element_generic_tuple_type(source) && self.tuple_info(source).is_some_and(|i| !i.readonly) {
            let e = self.type_arguments(source)[0];
            let result = self.is_related_to(r, e, target, RF_SOURCE);
            if result != FALSE {
                return result;
            }
        }
        if self.is_single_element_generic_tuple_type(target) {
            let readonly = self.tuple_info(target).is_some_and(|i| i.readonly);
            let base = self.base_constraint_or_type(source);
            if readonly || self.is_mutable_array_or_tuple(base) {
                let e = self.type_arguments(target)[0];
                let result = self.is_related_to(r, source, e, RF_TARGET);
                if result != FALSE {
                    return result;
                }
            }
        }
        if let Some(result) = self.related_to_target_kind(r, source, target, is) {
            return result;
        }
        if sf.intersects(TypeFlags::TYPE_VARIABLE) {
            if !(sf.intersects(TypeFlags::INDEXED_ACCESS) && tf.intersects(TypeFlags::INDEXED_ACCESS)) {
                let constraint = self.constraint_of_type(source).unwrap_or(self.unknown);
                let result = self.is_related_to_ex(r, constraint, target, RF_SOURCE, is);
                if result != FALSE {
                    return result;
                }
                let with_this = self.get_type_with_this_argument(constraint, Some(source));
                let result = self.is_related_to_ex(r, with_this, target, RF_SOURCE, is);
                if result != FALSE {
                    return result;
                }
                if self.is_mapped_type_generic_indexed_access(source)
                    && let TypeData::IndexedAccess { object, index, .. } = self.ty(source).data
                    && let Some(ic) = self.constraint_of_type(index)
                {
                    let a = self.get_indexed_access_type(object, ic);
                    let result = self.is_related_to(r, a, target, RF_SOURCE);
                    if result != FALSE {
                        return result;
                    }
                }
            }
        } else if let TypeData::Index { target: st } = self.ty(source).data {
            let deferred_mapped = self.should_defer_index_type(st) && self.object_flags(st).intersects(ObjectFlags::MAPPED);
            let result = self.is_related_to(r, self.string_number_symbol, target, RF_SOURCE);
            if result != FALSE {
                return result;
            }
            if deferred_mapped {
                let name_type = self.name_type_from_mapped_type(st);
                let keys = match name_type {
                    Some(n) if self.is_mapped_type_with_keyof_constraint_declaration(st) => self.apparent_mapped_type_keys(n, st),
                    Some(n) => n,
                    None => self.constraint_type_from_mapped_type(st),
                };
                let result = self.is_related_to(r, keys, target, RF_SOURCE);
                if result != FALSE {
                    return result;
                }
            }
        } else if let TypeData::Conditional { root, check, extends, .. } = self.ty(source).data {
            let stack = r.source_stack.clone();
            if self.is_deeply_nested_type(source, &stack, 10) {
                return MAYBE;
            }
            if let TypeData::Conditional { check: tc, extends: te, .. } = self.ty(target).data {
                let params = self.conditional_infer_params(root);
                let mut source_extends = extends;
                let mut mapper = None;
                if !params.is_empty() {
                    let ctx = self.new_inference_context(&params, None, crate::inference::IF_NONE, Some(r.relation));
                    self.infer_types(ctx, te, source_extends, crate::inference::P_NO_CONSTRAINTS | crate::inference::P_ALWAYS_STRICT, false);
                    let m = self.inference_context(ctx).mapper;
                    source_extends = self.instantiate_type(source_extends, Some(m));
                    mapper = Some(m);
                }
                if self.is_type_identical_to(source_extends, te)
                    && (self.is_related_to(r, check, tc, RF_BOTH) != FALSE || self.is_related_to(r, tc, check, RF_BOTH) != FALSE)
                {
                    let st = self.true_type_from_conditional_type(source);
                    let st = self.instantiate_type(st, mapper);
                    let tt = self.true_type_from_conditional_type(target);
                    let mut result = self.is_related_to(r, st, tt, RF_BOTH);
                    if result != FALSE {
                        let (a, b) = (self.false_type_from_conditional_type(source), self.false_type_from_conditional_type(target));
                        result &= self.is_related_to(r, a, b, RF_BOTH);
                    }
                    if result != FALSE {
                        return result;
                    }
                }
            }
            let default_constraint = self.default_constraint_of_conditional_type(source);
            let result = self.is_related_to(r, default_constraint, target, RF_SOURCE);
            if result != FALSE {
                return result;
            }
            if !tf.intersects(TypeFlags::CONDITIONAL)
                && self.has_non_circular_base_constraint(source)
                && let Some(dc) = self.constraint_of_distributive_conditional_type(source)
            {
                let result = self.is_related_to(r, dc, target, RF_SOURCE);
                if result != FALSE {
                    return result;
                }
            }
        } else if sf.intersects(TypeFlags::TEMPLATE_LITERAL) && !tf.intersects(TypeFlags::OBJECT) {
            if !tf.intersects(TypeFlags::TEMPLATE_LITERAL)
                && let Some(c) = self.base_constraint_of_type(source)
                && c != source
            {
                let result = self.is_related_to(r, c, target, RF_SOURCE);
                if result != FALSE {
                    return result;
                }
            }
        } else if let TypeData::StringMapping { symbol: ss, target: st } = self.ty(source).data {
            if let TypeData::StringMapping { symbol: ts, target: tt } = self.ty(target).data {
                if ss != ts {
                    return FALSE;
                }
                let result = self.is_related_to(r, st, tt, RF_BOTH);
                if result != FALSE {
                    return result;
                }
            } else if let Some(c) = self.base_constraint_of_type(source) {
                let result = self.is_related_to(r, c, target, RF_SOURCE);
                if result != FALSE {
                    return result;
                }
            }
        } else {
            return self.object_related_to(r, source, target, is, variance_failed);
        }
        FALSE
    }

    /// The `switch` on the target's kind in `structuredTypeRelatedToWorker`:
    /// `Some` where it decides.
    fn related_to_target_kind(&mut self, r: &mut Relater, source: TypeId, target: TypeId, is: u8) -> Option<Ternary> {
        let (sf, tf) = (self.flags(source), self.flags(target));
        if tf.intersects(TypeFlags::TYPE_PARAMETER) {
            if self.object_flags(source).intersects(ObjectFlags::MAPPED) && self.name_type_from_mapped_type(source).is_none() {
                let keys = self.get_index_type(target);
                let constraint = self.constraint_type_from_mapped_type(source);
                if self.is_related_to(r, keys, constraint, RF_BOTH) != FALSE && self.mapped_type_modifiers(source) & INCLUDE_OPTIONAL == 0 {
                    let template = self.template_type_from_mapped_type(source);
                    let tp = self.type_parameter_from_mapped_type(source);
                    let access = self.get_indexed_access_type(target, tp);
                    let result = self.is_related_to(r, template, access, RF_BOTH);
                    if result != FALSE {
                        return Some(result);
                    }
                }
            }
            if r.relation == Relation::Comparable && sf.intersects(TypeFlags::TYPE_PARAMETER) {
                if let Some(c) = self.constraint_of_type_parameter(source)
                    && self.distributed(c).iter().any(|x| self.flags(*x).intersects(TypeFlags::TYPE_PARAMETER))
                {
                    return Some(self.is_related_to(r, c, target, RF_SOURCE));
                }
                return Some(FALSE);
            }
        } else if let TypeData::IndexedAccess { object: to, index: ti, .. } = self.ty(target).data {
            if let TypeData::IndexedAccess { object: so, index: si, .. } = self.ty(source).data {
                let mut result = self.is_related_to(r, so, to, RF_BOTH);
                if result != FALSE {
                    result &= self.is_related_to(r, si, ti, RF_BOTH);
                }
                if result != FALSE {
                    return Some(result);
                }
            }
            if matches!(r.relation, Relation::Assignable | Relation::Comparable) {
                let base_object = self.base_constraint_or_type(to);
                let base_index = self.base_constraint_or_type(ti);
                if !self.is_generic_object_type(base_object)
                    && !self.is_generic_index_type(base_index)
                    && let Some(c) = self.get_indexed_access_type_or_undefined(base_object, base_index, None)
                {
                    let result = self.is_related_to_ex(r, source, c, RF_TARGET, is);
                    if result != FALSE {
                        return Some(result);
                    }
                }
            }
        } else if let TypeData::Index { target: tt } = self.ty(target).data {
            if let TypeData::Index { target: st } = self.ty(source).data {
                let result = self.is_related_to(r, tt, st, RF_BOTH);
                if result != FALSE {
                    return Some(result);
                }
            }
            if self.is_tuple_type(tt) {
                let keys = self.known_keys_of_tuple_type(tt);
                let result = self.is_related_to(r, source, keys, RF_TARGET);
                if result != FALSE {
                    return Some(result);
                }
            } else if let Some(c) = self.simplified_type_or_constraint(tt) {
                let keys = self.get_index_type(c);
                if self.is_related_to(r, source, keys, RF_TARGET) == TRUE {
                    return Some(TRUE);
                }
            } else if self.is_generic_mapped_type(tt) {
                let name_type = self.name_type_from_mapped_type(tt);
                let keys = match name_type {
                    Some(n) if self.is_mapped_type_with_keyof_constraint_declaration(tt) => {
                        let apparent = self.apparent_mapped_type_keys(n, tt);
                        self.get_union_type(&[apparent, n])
                    }
                    Some(n) => n,
                    None => self.constraint_type_from_mapped_type(tt),
                };
                if self.is_related_to(r, source, keys, RF_TARGET) == TRUE {
                    return Some(TRUE);
                }
            }
        } else if let TypeData::Conditional { root, check, extends, .. } = self.ty(target).data {
            let stack = r.target_stack.clone();
            if self.is_deeply_nested_type(target, &stack, 10) {
                return Some(MAYBE);
            }
            let same_root = matches!(self.ty(source).data, TypeData::Conditional { root: sr, .. } if sr == root);
            if self.conditional_infer_params(root).is_empty() && !self.is_distribution_dependent(root) && !same_root {
                let (pc, pe) = (self.permissive_instantiation(check), self.permissive_instantiation(extends));
                let skip_true = !self.is_type_assignable_to(pc, pe);
                let skip_false = !skip_true && {
                    let (rc, re) = (self.restrictive_instantiation(check), self.restrictive_instantiation(extends));
                    self.is_type_assignable_to(rc, re)
                };
                let mut result = if skip_true {
                    TRUE
                } else {
                    let t = self.true_type_from_conditional_type(target);
                    self.is_related_to_ex(r, source, t, RF_TARGET, is)
                };
                if result != FALSE {
                    if !skip_false {
                        let f = self.false_type_from_conditional_type(target);
                        result &= self.is_related_to_ex(r, source, f, RF_TARGET, is);
                    }
                    if result != FALSE {
                        return Some(result);
                    }
                }
            }
        } else if tf.intersects(TypeFlags::TEMPLATE_LITERAL) {
            if sf.intersects(TypeFlags::TEMPLATE_LITERAL) {
                if r.relation == Relation::Comparable {
                    return Some(if self.template_literal_types_definitely_unrelated(source, target) { FALSE } else { TRUE });
                }
                let m = self.mapper(Mapper::ReportUnreliable);
                self.instantiate_type(source, Some(m));
            }
            if self.is_type_matched_by_template_literal_type(source, target, &mut |c: &mut Self, s, t| c.is_related_to(r, s, t, RF_BOTH)) {
                return Some(TRUE);
            }
        } else if tf.intersects(TypeFlags::STRING_MAPPING) {
            if !sf.intersects(TypeFlags::STRING_MAPPING) && self.is_member_of_string_mapping(source, target) {
                return Some(TRUE);
            }
        } else if r.relation != Relation::Identity && self.is_generic_mapped_type(target) {
            return self.related_to_generic_mapped_target(r, source, target);
        }
        None
    }

    /// A source `S` against `{ [P in Q]: T }` or `{ [P in Q as R]: T }`.
    fn related_to_generic_mapped_target(&mut self, r: &mut Relater, source: TypeId, target: TypeId) -> Option<Ternary> {
        let keys_remapped = self.name_type_from_mapped_type(target).is_some();
        let template = self.template_type_from_mapped_type(target);
        let modifiers = self.mapped_type_modifiers(target);
        if modifiers & EXCLUDE_OPTIONAL != 0 {
            return None;
        }
        let tp = self.type_parameter_from_mapped_type(target);
        if !keys_remapped && matches!(self.ty(template).data, TypeData::IndexedAccess { object, index, .. } if object == source && index == tp) {
            return Some(TRUE);
        }
        if self.is_generic_mapped_type(source) {
            return None;
        }
        let target_keys =
            if keys_remapped { self.name_type_from_mapped_type(target).unwrap_or(self.never) } else { self.constraint_type_from_mapped_type(target) };
        let source_keys = self.get_index_type_ex(source, false, true);
        let include_optional = modifiers & INCLUDE_OPTIONAL != 0;
        let filtered = if include_optional { Some(self.get_intersection_type(&[target_keys, source_keys], None)) } else { None };
        let applies = match filtered {
            Some(f) => !self.flags(f).intersects(TypeFlags::NEVER),
            None => self.is_related_to(r, target_keys, source_keys, RF_BOTH) != FALSE,
        };
        if !applies {
            return None;
        }
        let non_null = self.filter_type(template, |c, x| !c.flags(x).intersects(TypeFlags::NULLABLE));
        if !keys_remapped
            && let TypeData::IndexedAccess { object, index, .. } = self.ty(non_null).data
            && index == tp
        {
            let result = self.is_related_to(r, source, object, RF_TARGET);
            if result != FALSE {
                return Some(result);
            }
        } else {
            let indexing = if keys_remapped {
                filtered.unwrap_or(target_keys)
            } else if let Some(f) = filtered {
                self.get_intersection_type(&[f, tp], None)
            } else {
                tp
            };
            let access = self.get_indexed_access_type(source, indexing);
            let result = self.is_related_to(r, access, template, RF_BOTH);
            if result != FALSE {
                return Some(result);
            }
        }
        None
    }

    /// The `default` arm of `structuredTypeRelatedToWorker`: objects.
    fn object_related_to(&mut self, r: &mut Relater, source: TypeId, target: TypeId, is: u8, variance_failed: bool) -> Ternary {
        let mut variance_failed = variance_failed;
        if !matches!(r.relation, Relation::Subtype | Relation::StrictSubtype) && self.is_partial_mapped_type(target) && self.is_empty_object_type(source) {
            return TRUE;
        }
        if self.is_generic_mapped_type(target) {
            if self.is_generic_mapped_type(source) {
                let result = self.mapped_type_related_to(r, source, target);
                if result != FALSE {
                    return result;
                }
            }
            return FALSE;
        }
        let source_is_primitive = self.flags(source).intersects(TypeFlags::PRIMITIVE);
        let source = if r.relation != Relation::Identity {
            self.apparent_type(source)
        } else if self.is_generic_mapped_type(source) {
            return FALSE;
        } else {
            source
        };
        let tf = self.flags(target);
        let (st, tt) = (self.reference_target(source), self.reference_target(target));
        if let (Some(st), Some(tt)) = (st, tt)
            && st == tt
            && !self.is_tuple_type(source)
            && !self.relation_caches.marker_types.contains(&source)
            && !self.relation_caches.marker_types.contains(&target)
        {
            if self.is_empty_array_literal_type(source) {
                return TRUE;
            }
            let variances = self.get_variances(st);
            if variances.is_empty() {
                return UNKNOWN;
            }
            let (sa, ta) = (self.type_arguments(source), self.type_arguments(target));
            if let Some(result) = self.relate_variances(r, &sa, &ta, &variances, is, &mut variance_failed) {
                return result;
            }
        } else if self.is_array_type(target)
            && ((self.is_readonly_array_type(target) && self.distributed(source).into_iter().all(|x| self.is_array_or_tuple_type(x)))
                || self.distributed(source).into_iter().all(|x| self.is_mutable_tuple_type(x)))
        {
            if r.relation != Relation::Identity {
                let a = self.get_index_type_of_type_or(source, self.number, self.any);
                let b = self.get_index_type_of_type_or(target, self.number, self.any);
                return self.is_related_to(r, a, b, RF_BOTH);
            }
            return FALSE;
        } else if self.is_generic_tuple_type(source) && self.is_tuple_type(target) && !self.is_generic_tuple_type(target) {
            let c = self.base_constraint_or_type(source);
            if c != source {
                return self.is_related_to(r, c, target, RF_SOURCE);
            }
        } else if matches!(r.relation, Relation::Subtype | Relation::StrictSubtype)
            && self.is_empty_object_type(target)
            && self.object_flags(target).intersects(ObjectFlags::FRESH_LITERAL)
            && !self.is_empty_object_type(source)
        {
            return FALSE;
        }
        let sf = self.flags(source);
        if sf.intersects(TypeFlags::OBJECT | TypeFlags::INTERSECTION) && tf.intersects(TypeFlags::OBJECT) {
            let mut result = self.properties_related_to(r, source, target, &[], false, is);
            if result != FALSE {
                result &= self.signatures_related_to(r, source, target, false, is);
                if result != FALSE {
                    result &= self.signatures_related_to(r, source, target, true, is);
                    if result != FALSE {
                        result &= self.index_signatures_related_to(r, source, target, source_is_primitive, is);
                    }
                }
            }
            if result != FALSE && !variance_failed {
                return result;
            }
        }
        if sf.intersects(TypeFlags::OBJECT | TypeFlags::INTERSECTION) && tf.intersects(TypeFlags::UNION) {
            let object_only = self.filter_type(target, |c, x| c.flags(x).intersects(TypeFlags::OBJECT | TypeFlags::INTERSECTION | TypeFlags::SUBSTITUTION));
            if self.flags(object_only).intersects(TypeFlags::UNION) {
                let result = self.type_related_to_discriminated_type(r, source, object_only);
                if result != FALSE {
                    return result;
                }
            }
        }
        FALSE
    }

    /// `isPartialMappedType`.
    fn is_partial_mapped_type(&self, t: TypeId) -> bool {
        self.object_flags(t).intersects(ObjectFlags::MAPPED) && self.mapped_type_modifiers(t) & INCLUDE_OPTIONAL != 0
    }

    /// `getApparentMappedTypeKeys`.
    fn apparent_mapped_type_keys(&mut self, name_type: TypeId, target: TypeId) -> TypeId {
        let modifiers = self.modifiers_type_from_mapped_type(target);
        let modifiers = self.apparent_type(modifiers);
        let mapper = match &self.ty(target).data {
            TypeData::Object(ObjectKind::Mapped { mapper, .. }) => *mapper,
            _ => None,
        };
        let tp = self.type_parameter_from_mapped_type(target);
        let mut keys = Vec::new();
        for k in self.mapped_type_property_key_types(modifiers, false) {
            let m = self.append_type_mapping(mapper, tp, k);
            keys.push(self.instantiate_type(name_type, Some(m)));
        }
        self.get_union_type(&keys)
    }

    /// `typeArgumentsRelatedTo`.
    fn type_arguments_related_to(&mut self, r: &mut Relater, sources: &[TypeId], targets: &[TypeId], variances: &[VarianceFlags], is: u8) -> Ternary {
        if sources.len() != targets.len() && r.relation == Relation::Identity {
            return FALSE;
        }
        let mut result = TRUE;
        for i in 0..sources.len().min(targets.len()) {
            let flags = variances.get(i).copied().unwrap_or(VarianceFlags::COVARIANT);
            let variance = flags.variance();
            if variance == VarianceFlags::INDEPENDENT {
                continue;
            }
            let (s, t) = (sources[i], targets[i]);
            let related = if flags.intersects(VarianceFlags::UNMEASURABLE) {
                if r.relation == Relation::Identity { self.is_related_to(r, s, t, RF_BOTH) } else { self.compare_types_identical(s, t) }
            } else {
                if !self.relation_caches.variance_stack.is_empty() && flags.intersects(VarianceFlags::UNRELIABLE) {
                    let m = self.mapper(Mapper::ReportUnreliable);
                    self.instantiate_type(s, Some(m));
                }
                if variance == VarianceFlags::COVARIANT {
                    self.is_related_to_ex(r, s, t, RF_BOTH, is)
                } else if variance == VarianceFlags::CONTRAVARIANT {
                    self.is_related_to_ex(r, t, s, RF_BOTH, is)
                } else if variance == VarianceFlags::BIVARIANT {
                    let x = self.is_related_to(r, t, s, RF_BOTH);
                    if x == FALSE { self.is_related_to_ex(r, s, t, RF_BOTH, is) } else { x }
                } else {
                    let x = self.is_related_to_ex(r, s, t, RF_BOTH, is);
                    if x == FALSE { FALSE } else { x & self.is_related_to_ex(r, t, s, RF_BOTH, is) }
                }
            };
            if related == FALSE {
                return FALSE;
            }
            result &= related;
        }
        result
    }

    /// `mappedTypeRelatedTo`.
    fn mapped_type_related_to(&mut self, r: &mut Relater, source: TypeId, target: TypeId) -> Ternary {
        let modifiers_related = r.relation == Relation::Comparable
            || (r.relation == Relation::Identity && self.mapped_type_modifiers(source) == self.mapped_type_modifiers(target))
            || (r.relation != Relation::Identity && self.combined_mapped_type_optionality(source) <= self.combined_mapped_type_optionality(target));
        if !modifiers_related {
            return FALSE;
        }
        let target_constraint = self.constraint_type_from_mapped_type(target);
        let report = if self.combined_mapped_type_optionality(source) < 0 { Mapper::ReportUnmeasurable } else { Mapper::ReportUnreliable };
        let report = self.mapper(report);
        let sc = self.constraint_type_from_mapped_type(source);
        let source_constraint = self.instantiate_type(sc, Some(report));
        let result = self.is_related_to(r, target_constraint, source_constraint, RF_BOTH);
        if result == FALSE {
            return FALSE;
        }
        let (sp, tp) = (self.type_parameter_from_mapped_type(source), self.type_parameter_from_mapped_type(target));
        let m = self.mapper(Mapper::Array { sources: vec![sp], targets: vec![tp] });
        let sn = self.name_type_from_mapped_type(source).map(|n| self.instantiate_type(n, Some(m)));
        let tn = self.name_type_from_mapped_type(target).map(|n| self.instantiate_type(n, Some(m)));
        if sn != tn {
            return FALSE;
        }
        let st = self.template_type_from_mapped_type(source);
        let st = self.instantiate_type(st, Some(m));
        let tt = self.template_type_from_mapped_type(target);
        result & self.is_related_to(r, st, tt, RF_BOTH)
    }

    /// `typeRelatedToDiscriminatedType`: an object against a discriminated
    /// union, related where every combination of its discriminants has a
    /// constituent that takes the rest of it.
    fn type_related_to_discriminated_type(&mut self, r: &mut Relater, source: TypeId, target: TypeId) -> Ternary {
        let props = self.get_properties_of_type(source);
        let discriminants = self.find_discriminant_properties(&props, target);
        if discriminants.is_empty() {
            return FALSE;
        }
        let mut combinations = 1usize;
        for p in &discriminants {
            let t = self.get_non_missing_type_of_symbol(*p);
            combinations *= self.count_types(t);
            if combinations > 25 || combinations == 0 {
                return FALSE;
            }
        }
        let mut discriminant_types = Vec::with_capacity(discriminants.len());
        let mut excluded = Vec::with_capacity(discriminants.len());
        for p in &discriminants {
            let t = self.get_non_missing_type_of_symbol(*p);
            discriminant_types.push(self.distributed(t));
            excluded.push(self.symbols.get(*p).name.clone());
        }
        let mut matching = Vec::new();
        for i in 0..combinations {
            let mut combination = vec![self.never; discriminant_types.len()];
            let mut n = i;
            for j in (0..discriminant_types.len()).rev() {
                let types = &discriminant_types[j];
                combination[j] = types[n % types.len()];
                n /= types.len();
            }
            let mut has_match = false;
            'outer: for t in self.ty(target).types().to_vec() {
                for (k, sp) in discriminants.iter().enumerate() {
                    let name = self.symbols.get(*sp).name.clone();
                    let Some(tp) = self.get_property_of_type(t, &name) else { continue 'outer };
                    if *sp == tp {
                        continue;
                    }
                    let related = self.property_related_to(r, *sp, tp, Some(combination[k]), IS_NONE, true);
                    if related == FALSE {
                        continue 'outer;
                    }
                }
                if !matching.contains(&t) {
                    matching.push(t);
                }
                has_match = true;
            }
            if !has_match {
                return FALSE;
            }
        }
        let mut result = TRUE;
        for t in matching {
            result &= self.properties_related_to(r, source, t, &excluded, false, IS_NONE);
            if result != FALSE {
                result &= self.signatures_related_to(r, source, t, false, IS_NONE);
                if result != FALSE {
                    result &= self.signatures_related_to(r, source, t, true, IS_NONE);
                    if result != FALSE && !(self.is_tuple_type(source) && self.is_tuple_type(t)) {
                        result &= self.index_signatures_related_to(r, source, t, false, IS_NONE);
                    }
                }
            }
            if result == FALSE {
                return result;
            }
        }
        result
    }

    /// `countTypes`.
    fn count_types(&self, t: TypeId) -> usize {
        if self.flags(t).intersects(TypeFlags::UNION) {
            self.ty(t).types().len()
        } else if self.flags(t).intersects(TypeFlags::NEVER) {
            0
        } else {
            1
        }
    }

    // ---------------------------------------------------------- properties

    /// `propertiesRelatedTo`.
    fn properties_related_to(&mut self, r: &mut Relater, source: TypeId, target: TypeId, excluded: &[String], optionals_only: bool, is: u8) -> Ternary {
        if r.relation == Relation::Identity {
            return self.properties_identical_to(r, source, target, excluded);
        }
        let mut result = TRUE;
        if self.is_tuple_type(target) {
            if self.is_array_or_tuple_type(source) {
                return self.tuple_elements_related_to(r, source, target, excluded, is);
            }
            if self.tuple_info(target).is_some_and(|i| i.combined_flags.intersects(ElementFlags::VARIABLE)) {
                return FALSE;
            }
        }
        let require_optional = matches!(r.relation, Relation::Subtype | Relation::StrictSubtype)
            && !self.object_flags(source).intersects(ObjectFlags::OBJECT_LITERAL)
            && !self.is_empty_array_literal_type(source)
            && !self.is_tuple_type(source);
        if self.get_unmatched_property(source, target, require_optional).is_some() {
            return FALSE;
        }
        if self.object_flags(target).intersects(ObjectFlags::OBJECT_LITERAL) {
            for sp in self.get_properties_of_type(source) {
                let name = self.symbols.get(sp).name.clone();
                if excluded.contains(&name) {
                    continue;
                }
                if self.get_property_of_object_type(target, &name).is_none() {
                    return FALSE;
                }
            }
        }
        let numeric_names_only = self.is_tuple_type(source) && self.is_tuple_type(target);
        for tp in self.get_properties_of_type(target) {
            let name = {
                let tsym = self.symbols.get(tp);
                if tsym.flags.intersects(SymbolFlags::PROTOTYPE)
                    || (optionals_only && !tsym.flags.intersects(SymbolFlags::OPTIONAL))
                    || excluded.contains(&tsym.name)
                    || (numeric_names_only && !crate::properties::is_numeric_literal_name(&tsym.name) && tsym.name != "length")
                {
                    continue;
                }
                tsym.name.clone()
            };
            if let Some(sp) = self.get_property_of_type(source, &name)
                && sp != tp
            {
                let related = self.property_related_to(r, sp, tp, None, is, r.relation == Relation::Comparable);
                if related == FALSE {
                    return FALSE;
                }
                result &= related;
            }
        }
        result
    }

    /// The tuple arm of `propertiesRelatedTo`: an array or tuple source
    /// against a tuple target, element by element.
    fn tuple_elements_related_to(&mut self, r: &mut Relater, source: TypeId, target: TypeId, excluded: &[String], is: u8) -> Ternary {
        let Some(ti) = self.tuple_info(target) else { return FALSE };
        let si = self.tuple_info(source);
        if !ti.readonly && (self.is_readonly_array_type(source) || si.as_ref().is_some_and(|i| i.readonly)) {
            return FALSE;
        }
        let source_arity = self.type_reference_arity(source);
        let target_arity = self.type_reference_arity(target);
        let source_rest = si.as_ref().is_none_or(|i| i.combined_flags.intersects(ElementFlags::REST));
        let target_has_rest = ti.combined_flags.intersects(ElementFlags::REST);
        let target_has_variable = ti.combined_flags.intersects(ElementFlags::VARIABLE);
        let source_min = si.as_ref().map_or(0, |i| i.min_length);
        let target_min = ti.min_length;
        if !source_rest && source_arity < target_min {
            return FALSE;
        }
        if !target_has_variable && target_arity < source_min {
            return FALSE;
        }
        if !target_has_variable && (source_rest || target_arity < source_arity) {
            return FALSE;
        }
        let sa = self.type_arguments(source);
        let ta = self.type_arguments(target);
        let non_rest = ElementFlags::REQUIRED | ElementFlags::OPTIONAL | ElementFlags::VARIADIC;
        let target_start = start_element_count(&ti, non_rest);
        let target_end = end_element_count(&ti, non_rest);
        let mut can_exclude = !excluded.is_empty();
        let mut result = TRUE;
        for (sp, &source_type) in sa.iter().enumerate().take(source_arity) {
            let source_flags = si.as_ref().map_or(ElementFlags::REST, |i| i.element_flags[sp]);
            let from_end = source_arity - 1 - sp;
            let target_pos = if target_has_rest && sp >= target_start {
                target_arity as isize - 1 - from_end.min(target_end) as isize
            } else {
                if sp >= target_arity {
                    return FALSE;
                }
                sp as isize
            };
            let target_flags = if target_pos >= 0 { ti.element_flags[target_pos as usize] } else { ElementFlags::NONE };
            if target_flags.intersects(ElementFlags::VARIADIC) && !source_flags.intersects(ElementFlags::VARIADIC) {
                return FALSE;
            }
            if source_flags.intersects(ElementFlags::VARIADIC) && !target_flags.intersects(ElementFlags::VARIABLE) {
                return FALSE;
            }
            if target_flags.intersects(ElementFlags::REQUIRED) && !source_flags.intersects(ElementFlags::REQUIRED) {
                return FALSE;
            }
            if can_exclude {
                if source_flags.intersects(ElementFlags::VARIABLE) || target_flags.intersects(ElementFlags::VARIABLE) {
                    can_exclude = false;
                }
                if can_exclude && excluded.contains(&sp.to_string()) {
                    continue;
                }
            }
            let Ok(tpos) = usize::try_from(target_pos) else { return FALSE };
            let target_type = ta[tpos];
            let check = if source_flags.intersects(ElementFlags::VARIADIC) && target_flags.intersects(ElementFlags::REST) {
                self.create_array_type(target_type, false)
            } else {
                target_type
            };
            let related = self.is_related_to_ex(r, source_type, check, RF_BOTH, is);
            if related == FALSE {
                return FALSE;
            }
            result &= related;
        }
        result
    }

    /// `getUnmatchedProperty`: a property the target requires and the
    /// source does not have.
    pub(crate) fn get_unmatched_property(&mut self, source: TypeId, target: TypeId, require_optional: bool) -> Option<SymbolId> {
        self.get_unmatched_property_ex(source, target, require_optional, false)
    }

    /// `getUnmatchedProperty`, with a unit-typed target property also
    /// unmatched where the source's has another value.
    pub(crate) fn get_unmatched_property_ex(&mut self, source: TypeId, target: TypeId, require_optional: bool, match_discriminant: bool) -> Option<SymbolId> {
        for tp in self.get_properties_of_type(target) {
            let sym = self.symbols.get(tp);
            if require_optional || (!sym.flags.intersects(SymbolFlags::OPTIONAL) && !sym.check_flags.intersects(CheckFlags::PARTIAL)) {
                let name = sym.name.clone();
                match self.get_property_of_type(source, &name) {
                    None => return Some(tp),
                    Some(sp) if match_discriminant => {
                        let tt = self.get_type_of_symbol(tp);
                        if self.flags(tt).intersects(TypeFlags::UNIT) {
                            let st = self.get_type_of_symbol(sp);
                            if !(self.flags(st).intersects(TypeFlags::ANY) || self.get_regular_type(st) == self.get_regular_type(tt)) {
                                return Some(tp);
                            }
                        }
                    }
                    Some(_) => {}
                }
            }
        }
        None
    }

    /// `propertyRelatedTo`. `source_type` stands in for the source
    /// property's type where a discriminant is compared one constituent
    /// at a time.
    fn property_related_to(&mut self, r: &mut Relater, sp: SymbolId, tp: SymbolId, source_type: Option<TypeId>, is: u8, skip_optional: bool) -> Ternary {
        let sflags = self.declaration_modifier_flags(sp);
        let tflags = self.declaration_modifier_flags(tp);
        if sflags & modifier::PRIVATE != 0 || tflags & modifier::PRIVATE != 0 {
            if self.symbols.get(sp).value_declaration != self.symbols.get(tp).value_declaration {
                return FALSE;
            }
        } else if tflags & modifier::PROTECTED != 0 {
            if !self.is_valid_override_of(sp, tp) {
                return FALSE;
            }
        } else if sflags & modifier::PROTECTED != 0 {
            return FALSE;
        }
        if r.relation == Relation::StrictSubtype && self.is_readonly_symbol(sp) && !self.is_readonly_symbol(tp) {
            return FALSE;
        }
        let related = self.is_property_symbol_type_related(r, sp, tp, source_type, is);
        if related == FALSE {
            return FALSE;
        }
        let (sf, tf) = (self.symbols.get(sp).flags, self.symbols.get(tp).flags);
        if !skip_optional && sf.intersects(SymbolFlags::OPTIONAL) && tf.intersects(SymbolFlags::CLASS_MEMBER) && !tf.intersects(SymbolFlags::OPTIONAL) {
            return FALSE;
        }
        related
    }

    /// `isPropertySymbolTypeRelated`.
    fn is_property_symbol_type_related(&mut self, r: &mut Relater, sp: SymbolId, tp: SymbolId, source_type: Option<TypeId>, is: u8) -> Ternary {
        let target_is_optional = self.symbols.get(tp).check_flags.intersects(CheckFlags::PARTIAL);
        let tt = self.get_non_missing_type_of_symbol(tp);
        let effective_target = if target_is_optional { self.add_optionality_ex(tt) } else { tt };
        let mask = if r.relation == Relation::StrictSubtype { TypeFlags::ANY } else { TypeFlags::ANY_OR_UNKNOWN };
        if self.flags(effective_target).intersects(mask) {
            return TRUE;
        }
        let effective_source = match source_type {
            Some(t) => t,
            None => self.get_non_missing_type_of_symbol(sp),
        };
        self.is_related_to_ex(r, effective_source, effective_target, RF_BOTH, is)
    }

    /// `propertiesIdenticalTo`.
    fn properties_identical_to(&mut self, r: &mut Relater, source: TypeId, target: TypeId, excluded: &[String]) -> Ternary {
        if !self.flags(source).intersects(TypeFlags::OBJECT) || !self.flags(target).intersects(TypeFlags::OBJECT) {
            return FALSE;
        }
        let keep = |c: &Self, p: &SymbolId| !excluded.contains(&c.symbols.get(*p).name);
        let sp: Vec<SymbolId> = self.get_properties_of_object_type(source).into_iter().filter(|p| keep(self, p)).collect();
        let tp: Vec<SymbolId> = self.get_properties_of_object_type(target).into_iter().filter(|p| keep(self, p)).collect();
        if sp.len() != tp.len() {
            return FALSE;
        }
        let mut result = TRUE;
        for p in sp {
            let name = self.symbols.get(p).name.clone();
            let Some(q) = self.get_property_of_object_type(target, &name) else { return FALSE };
            let related = self.compare_properties(p, q, &mut |c: &mut Self, a, b| c.is_related_to(r, a, b, RF_BOTH));
            if related == FALSE {
                return FALSE;
            }
            result &= related;
        }
        result
    }

    // ---------------------------------------------------------- signatures

    /// `signaturesRelatedTo`.
    fn signatures_related_to(&mut self, r: &mut Relater, source: TypeId, target: TypeId, construct: bool, is: u8) -> Ternary {
        if r.relation == Relation::Identity {
            return self.signatures_identical_to(r, source, target, construct);
        }
        // `anyFunctionType` stands for a function inference skipped, and is a
        // subtype of every function type.
        if source == self.any_function_type {
            return TRUE;
        }
        if target == self.any_function_type {
            return FALSE;
        }
        let ss = self.get_signatures_of_type(source, construct);
        let ts = self.get_signatures_of_type(target, construct);
        if construct && !ss.is_empty() && !ts.is_empty() {
            if self.signature(ss[0]).is_abstract && !self.signature(ts[0]).is_abstract {
                return FALSE;
            }
            if !self.constructor_visibilities_are_compatible(ss[0], ts[0]) {
                return FALSE;
            }
        }
        let mut result = TRUE;
        let (so, to) = (self.object_flags(source), self.object_flags(target));
        let same_symbol = self.ty(source).symbol.is_some() && self.ty(source).symbol == self.ty(target).symbol;
        let same_target = matches!(
            (&self.ty(source).data, &self.ty(target).data),
            (
                TypeData::Object(ObjectKind::Anonymous { target: Some(a), .. }),
                TypeData::Object(ObjectKind::Anonymous { target: Some(b), .. }),
            ) if a == b
        );
        let same_instantiated =
            so.intersects(ObjectFlags::INSTANTIATED) && to.intersects(ObjectFlags::INSTANTIATED) && (same_symbol || same_target);
        let same_reference =
            so.intersects(ObjectFlags::REFERENCE) && to.intersects(ObjectFlags::REFERENCE) && self.reference_target(source) == self.reference_target(target);
        if same_instantiated || same_reference {
            for (i, t) in ts.iter().enumerate() {
                let Some(s) = ss.get(i) else { return FALSE };
                let related = self.signature_related_to(r, *s, *t, true, is);
                if related == FALSE {
                    return FALSE;
                }
                result &= related;
            }
        } else if ss.len() == 1 && ts.len() == 1 {
            let erase = r.relation == Relation::Comparable;
            result = self.signature_related_to(r, ss[0], ts[0], erase, is);
        } else {
            'outer: for t in &ts {
                for s in &ss {
                    let related = self.signature_related_to(r, *s, *t, true, is);
                    if related != FALSE {
                        result &= related;
                        continue 'outer;
                    }
                }
                return FALSE;
            }
        }
        result
    }

    /// `constructorVisibilitiesAreCompatible`.
    fn constructor_visibilities_are_compatible(&mut self, source: SignatureId, target: SignatureId) -> bool {
        let (Some(sd), Some(td)) = (self.signature(source).declaration, self.signature(target).declaration) else { return true };
        let (sa, ta) = (self.constructor_accessibility(sd), self.constructor_accessibility(td));
        ta == modifier::PRIVATE || (ta == modifier::PROTECTED && sa != modifier::PRIVATE) || (ta != modifier::PROTECTED && sa == 0)
    }

    fn constructor_accessibility(&self, d: crate::symbol::Decl) -> u8 {
        let accessibility = |a: Option<oxc_ast::ast::TSAccessibility>| match a {
            Some(oxc_ast::ast::TSAccessibility::Private) => modifier::PRIVATE,
            Some(oxc_ast::ast::TSAccessibility::Protected) => modifier::PROTECTED,
            _ => 0,
        };
        match self.kind(d) {
            oxc_ast::AstKind::MethodDefinition(m) => accessibility(m.accessibility),
            oxc_ast::AstKind::Function(_) => match self.sem(d.file).nodes().parent_kind(d.node) {
                oxc_ast::AstKind::MethodDefinition(m) => accessibility(m.accessibility),
                _ => 0,
            },
            _ => 0,
        }
    }

    /// `signatureRelatedTo`.
    fn signature_related_to(&mut self, r: &mut Relater, source: SignatureId, target: SignatureId, erase: bool, is: u8) -> Ternary {
        let mode = match r.relation {
            Relation::Subtype => SC_STRICT_TOP_SIGNATURE,
            Relation::StrictSubtype => SC_STRICT_TOP_SIGNATURE | SC_STRICT_ARITY,
            _ => SC_NONE,
        };
        let (source, target) = if erase { (self.erased_signature(source), self.erased_signature(target)) } else { (source, target) };
        let report = self.mapper(Mapper::ReportUnreliable);
        self.compare_signatures_related(source, target, mode, &mut |c: &mut Self, s, t| c.is_related_to_ex(r, s, t, RF_BOTH, is), Some(report))
    }

    /// `signaturesIdenticalTo`.
    fn signatures_identical_to(&mut self, r: &mut Relater, source: TypeId, target: TypeId, construct: bool) -> Ternary {
        let ss = self.get_signatures_of_type(source, construct);
        let ts = self.get_signatures_of_type(target, construct);
        if ss.len() != ts.len() {
            return FALSE;
        }
        let mut result = TRUE;
        for (s, t) in ss.iter().zip(&ts) {
            let related = self.compare_signatures_identical(*s, *t, false, false, false, &mut |c: &mut Self, a, b| c.is_related_to(r, a, b, RF_BOTH));
            if related == FALSE {
                return FALSE;
            }
            result &= related;
        }
        result
    }

    /// `compareSignaturesRelated`.
    pub(crate) fn compare_signatures_related(
        &mut self,
        source: SignatureId,
        target: SignatureId,
        mode: u8,
        compare: &mut Compare<'_, Self>,
        report_unreliable: Option<MapperId>,
    ) -> Ternary {
        if source == target {
            return TRUE;
        }
        let source_top = self.is_top_signature(source);
        let target_top = self.is_top_signature(target);
        if !(mode & SC_STRICT_TOP_SIGNATURE != 0 && source_top) && target_top {
            return TRUE;
        }
        if mode & SC_STRICT_TOP_SIGNATURE != 0 && source_top && !target_top {
            return FALSE;
        }
        let target_count = self.parameter_count(target);
        if !self.has_effective_rest_parameter(target) {
            let more = if mode & SC_STRICT_ARITY != 0 {
                self.has_effective_rest_parameter(source) || self.parameter_count(source) > target_count
            } else {
                self.min_argument_count(source) > target_count
            };
            if more {
                return FALSE;
            }
        }
        let mut source = source;
        let mut target = target;
        let (stp, ttp) = (self.signature(source).type_parameters.clone(), self.signature(target).type_parameters.clone());
        if !stp.is_empty() && stp != ttp {
            target = self.canonical_signature(target);
            source = self.instantiate_signature_in_context_of(source, target, None);
        }
        let source_count = self.parameter_count(source);
        let source_rest = self.non_array_rest_type(source);
        let target_rest = self.non_array_rest_type(target);
        if let Some(rest) = source_rest.or(target_rest) {
            self.instantiate_type(rest, report_unreliable);
        }
        let strict_variance = mode & SC_CALLBACK == 0 && !self.is_method_like_signature(target);
        let mut result = TRUE;
        if let Some(st) = self.this_type_of_signature(source)
            && st != self.void
            && let Some(tt) = self.this_type_of_signature(target)
        {
            let mut related = FALSE;
            if !strict_variance {
                related = compare(self, st, tt);
            }
            if related == FALSE {
                related = compare(self, tt, st);
            }
            if related == FALSE {
                return FALSE;
            }
            result &= related;
        }
        let has_rest = source_rest.is_some() || target_rest.is_some();
        let param_count = if has_rest { source_count.min(target_count) } else { source_count.max(target_count) };
        let rest_index = if has_rest { param_count.checked_sub(1) } else { None };
        for i in 0..param_count {
            let st = if Some(i) == rest_index { Some(self.rest_or_any_type_at_position(source, i)) } else { self.try_type_at_position(source, i) };
            let tt = if Some(i) == rest_index { Some(self.rest_or_any_type_at_position(target, i)) } else { self.try_type_at_position(target, i) };
            let (Some(st), Some(tt)) = (st, tt) else { continue };
            if st == tt && mode & SC_STRICT_ARITY == 0 {
                continue;
            }
            let source_sig = if mode & SC_CALLBACK == 0 && !self.is_instantiated_generic_parameter(source, i) {
                let n = self.get_non_nullable_type(st);
                self.single_call_signature(n)
            } else {
                None
            };
            let target_sig = if mode & SC_CALLBACK == 0 && !self.is_instantiated_generic_parameter(target, i) {
                let n = self.get_non_nullable_type(tt);
                self.single_call_signature(n)
            } else {
                None
            };
            let callbacks = match (source_sig, target_sig) {
                (Some(a), Some(b)) => {
                    self.get_type_predicate_of_signature(a).is_none()
                        && self.get_type_predicate_of_signature(b).is_none()
                        && self.get_type_facts(st, TypeFacts::IS_UNDEFINED_OR_NULL) == self.get_type_facts(tt, TypeFacts::IS_UNDEFINED_OR_NULL)
                }
                _ => false,
            };
            let mut related = FALSE;
            if callbacks && let (Some(a), Some(b)) = (source_sig, target_sig) {
                let callback_mode = (mode & SC_STRICT_ARITY) | if strict_variance { SC_STRICT_CALLBACK } else { SC_BIVARIANT_CALLBACK };
                related = self.compare_signatures_related(b, a, callback_mode, compare, report_unreliable);
            } else {
                if mode & SC_CALLBACK == 0 && !strict_variance {
                    related = compare(self, st, tt);
                }
                if related == FALSE {
                    related = compare(self, tt, st);
                }
            }
            if related != FALSE && mode & SC_STRICT_ARITY != 0 {
                let (smin, tmin) = (self.min_argument_count(source), self.min_argument_count(target));
                if i >= smin && i < tmin && compare(self, st, tt) != FALSE {
                    related = FALSE;
                }
            }
            if related == FALSE {
                return FALSE;
            }
            result &= related;
        }
        if mode & SC_IGNORE_RETURN_TYPES == 0 {
            let tr = self.non_circular_return_type_of_signature(target);
            if tr == self.void || tr == self.any {
                return result;
            }
            let sr = self.non_circular_return_type_of_signature(source);
            if let Some(tp) = self.get_type_predicate_of_signature(target) {
                match self.get_type_predicate_of_signature(source) {
                    Some(sp) => result &= self.compare_type_predicate_related_to(&sp, &tp, compare),
                    None => {
                        if matches!(tp.kind, crate::flow::PredicateKind::Identifier | crate::flow::PredicateKind::This) {
                            return FALSE;
                        }
                    }
                }
            } else {
                let mut related = FALSE;
                if mode & SC_BIVARIANT_CALLBACK != 0 {
                    related = compare(self, tr, sr);
                }
                if related == FALSE {
                    related = compare(self, sr, tr);
                }
                result &= related;
            }
        }
        result
    }

    /// `compareTypePredicateRelatedTo`.
    fn compare_type_predicate_related_to(
        &mut self,
        source: &crate::flow::TypePredicate,
        target: &crate::flow::TypePredicate,
        compare: &mut Compare<'_, Self>,
    ) -> Ternary {
        if source.kind != target.kind {
            return FALSE;
        }
        if matches!(source.kind, crate::flow::PredicateKind::Identifier | crate::flow::PredicateKind::AssertsIdentifier)
            && source.parameter_index != target.parameter_index
        {
            return FALSE;
        }
        match (source.ty, target.ty) {
            (a, b) if a == b => TRUE,
            (Some(a), Some(b)) => compare(self, a, b),
            _ => FALSE,
        }
    }

    /// `getNonCircularReturnTypeOfSignature`.
    fn non_circular_return_type_of_signature(&mut self, s: SignatureId) -> TypeId {
        if self.signature(s).resolved_return.is_none() && self.find_resolution_cycle_start(crate::checker::Resolving::Return(s)).is_some() {
            return self.any;
        }
        self.return_type_of_signature(s)
    }

    /// `isTopSignature`: `(...args: any) => unknown` and its kin.
    fn is_top_signature(&mut self, s: SignatureId) -> bool {
        let sig = self.signature(s).clone();
        if !sig.type_parameters.is_empty() || sig.parameters.len() != 1 || !sig.has_rest {
            return false;
        }
        if let Some(this) = sig.this_parameter {
            let t = self.get_type_of_symbol(this);
            if !self.flags(t).intersects(TypeFlags::ANY) {
                return false;
            }
        }
        let param = self.get_type_of_symbol(sig.parameters[0]);
        let rest = if self.is_array_type(param) { self.type_arguments(param)[0] } else { param };
        let ret = self.return_type_of_signature(s);
        self.flags(rest).intersects(TypeFlags::ANY | TypeFlags::NEVER) && self.flags(ret).intersects(TypeFlags::ANY_OR_UNKNOWN)
    }

    /// `hasEffectiveRestParameter`.
    pub(crate) fn has_effective_rest_parameter(&mut self, s: SignatureId) -> bool {
        let sig = self.signature(s).clone();
        if !sig.has_rest || sig.parameters.is_empty() {
            return false;
        }
        let rest = self.get_type_of_symbol(*sig.parameters.last().expect("rest"));
        match self.tuple_info(rest) {
            Some(i) => i.combined_flags.intersects(ElementFlags::VARIABLE),
            None => true,
        }
    }

    /// `getNonArrayRestType`.
    fn non_array_rest_type(&mut self, s: SignatureId) -> Option<TypeId> {
        let r = self.effective_rest_type(s)?;
        if self.is_array_type(r) || self.flags(r).intersects(TypeFlags::ANY) { None } else { Some(r) }
    }

    /// `getRestOrAnyTypeAtPosition`.
    fn rest_or_any_type_at_position(&mut self, s: SignatureId, pos: usize) -> TypeId {
        let r = self.rest_type_at_position(s, pos, false);
        if self.is_array_type(r) {
            let e = self.type_arguments(r)[0];
            if self.flags(e).intersects(TypeFlags::ANY) {
                return self.any;
            }
        }
        r
    }

    /// `getSingleCallSignature`.
    fn single_call_signature(&mut self, t: TypeId) -> Option<SignatureId> {
        if !self.flags(t).intersects(TypeFlags::OBJECT) {
            return None;
        }
        let r = self.resolve_structured_type_members(t);
        if r.properties.is_empty() && r.index_infos.is_empty() && r.call_signatures.len() == 1 && r.construct_signatures.is_empty() {
            return Some(r.call_signatures[0]);
        }
        None
    }

    /// `isInstantiatedGenericParameter`.
    fn is_instantiated_generic_parameter(&mut self, s: SignatureId, pos: usize) -> bool {
        let Some(target) = self.signature(s).target else { return false };
        match self.try_type_at_position(target, pos) {
            Some(t) => self.is_generic_type(t),
            None => false,
        }
    }

    /// `getThisTypeOfSignature`.
    pub(crate) fn this_type_of_signature(&mut self, s: SignatureId) -> Option<TypeId> {
        let this = self.signature(s).this_parameter?;
        Some(self.get_type_of_symbol(this))
    }

    /// A method, method signature or constructor, whose parameters relate
    /// both ways under `strictFunctionTypes`.
    fn is_method_like_signature(&self, s: SignatureId) -> bool {
        self.signature(s).declaration.is_some_and(|d| match self.kind(d) {
            oxc_ast::AstKind::MethodDefinition(_) | oxc_ast::AstKind::TSMethodSignature(_) => true,
            oxc_ast::AstKind::Function(_) => matches!(self.sem(d.file).nodes().parent_kind(d.node), oxc_ast::AstKind::MethodDefinition(_)),
            _ => false,
        })
    }

    /// `getCanonicalSignature`: unconstrained cloned type parameters as
    /// their originals.
    fn canonical_signature(&mut self, s: SignatureId) -> SignatureId {
        let params = self.signature(s).type_parameters.clone();
        if params.is_empty() {
            return s;
        }
        let args: Vec<TypeId> = params
            .iter()
            .map(|tp| {
                let target = match self.ty(*tp).data {
                    TypeData::TypeParameter { target, .. } => target,
                    _ => None,
                };
                match target {
                    Some(t) if self.constraint_of_type_parameter(t).is_none() => t,
                    _ => *tp,
                }
            })
            .collect();
        self.get_signature_instantiation(s, args)
    }

    /// `getErasedSignature`: type parameters replaced by `any`.
    pub(crate) fn erased_signature(&mut self, s: SignatureId) -> SignatureId {
        let params = self.signature(s).type_parameters.clone();
        if params.is_empty() {
            return s;
        }
        self.get_signature_instantiation(s, vec![self.any; params.len()])
    }

    /// `compareSignaturesIdentical`.
    pub(crate) fn compare_signatures_identical(
        &mut self,
        source: SignatureId,
        target: SignatureId,
        partial_match: bool,
        ignore_this_types: bool,
        ignore_return_types: bool,
        compare: &mut Compare<'_, Self>,
    ) -> Ternary {
        if source == target {
            return TRUE;
        }
        if !self.is_matching_signature(source, target, partial_match) {
            return FALSE;
        }
        let (stp, ttp) = (self.signature(source).type_parameters.clone(), self.signature(target).type_parameters.clone());
        if stp.len() != ttp.len() {
            return FALSE;
        }
        let mut source = source;
        if !ttp.is_empty() {
            let m = self.mapper(Mapper::Array { sources: stp.clone(), targets: ttp.clone() });
            for (s, t) in stp.iter().zip(&ttp) {
                if s == t {
                    continue;
                }
                let sc = self.constraint_of_type_parameter(*s).unwrap_or(self.unknown);
                let sc = self.instantiate_type(sc, Some(m));
                let tc = self.constraint_of_type_parameter(*t).unwrap_or(self.unknown);
                if compare(self, sc, tc) == FALSE {
                    return FALSE;
                }
                let sd = self.default_of_type_parameter(*s).unwrap_or(self.unknown);
                let sd = self.instantiate_type(sd, Some(m));
                let td = self.default_of_type_parameter(*t).unwrap_or(self.unknown);
                if compare(self, sd, td) == FALSE {
                    return FALSE;
                }
            }
            source = self.instantiate_signature_ex(source, m, true);
        }
        let mut result = TRUE;
        if !ignore_this_types
            && let Some(st) = self.this_type_of_signature(source)
            && let Some(tt) = self.this_type_of_signature(target)
        {
            let related = compare(self, st, tt);
            if related == FALSE {
                return FALSE;
            }
            result &= related;
        }
        for i in 0..self.parameter_count(target) {
            let s = self.type_at_position(source, i);
            let t = self.type_at_position(target, i);
            let related = compare(self, t, s);
            if related == FALSE {
                return FALSE;
            }
            result &= related;
        }
        if !ignore_return_types {
            let sp = self.get_type_predicate_of_signature(source);
            let tp = self.get_type_predicate_of_signature(target);
            if sp.is_some() || tp.is_some() {
                result &= match (sp, tp) {
                    (Some(a), Some(b)) if a.kind == b.kind && a.parameter_index == b.parameter_index => match (a.ty, b.ty) {
                        (x, y) if x == y => TRUE,
                        (Some(x), Some(y)) => compare(self, x, y),
                        _ => FALSE,
                    },
                    _ => FALSE,
                };
            } else {
                let (a, b) = (self.return_type_of_signature(source), self.return_type_of_signature(target));
                result &= compare(self, a, b);
            }
        }
        result
    }

    /// `isMatchingSignature`.
    fn is_matching_signature(&mut self, source: SignatureId, target: SignatureId, partial_match: bool) -> bool {
        let (sc, tc) = (self.parameter_count(source), self.parameter_count(target));
        let (smin, tmin) = (self.min_argument_count(source), self.min_argument_count(target));
        let (sr, tr) = (self.has_effective_rest_parameter(source), self.has_effective_rest_parameter(target));
        (sc == tc && smin == tmin && sr == tr) || (partial_match && smin <= tmin)
    }

    // ---------------------------------------------------- index signatures

    /// `indexSignaturesRelatedTo`.
    fn index_signatures_related_to(&mut self, r: &mut Relater, source: TypeId, target: TypeId, source_is_primitive: bool, is: u8) -> Ternary {
        if r.relation == Relation::Identity {
            return self.index_signatures_identical_to(r, source, target);
        }
        let infos = self.index_infos_of_type(target);
        let target_has_string = infos.iter().any(|i| i.key == self.string);
        let mut result = TRUE;
        for info in &infos {
            let related =
                if r.relation != Relation::StrictSubtype && !source_is_primitive && target_has_string && self.flags(info.value).intersects(TypeFlags::ANY) {
                    TRUE
                } else if self.is_generic_mapped_type(source) && target_has_string {
                    let t = self.template_type_from_mapped_type(source);
                    self.is_related_to(r, t, info.value, RF_BOTH)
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

    /// `typeRelatedToIndexInfo`.
    fn type_related_to_index_info(&mut self, r: &mut Relater, source: TypeId, info: &IndexInfo, is: u8) -> Ternary {
        if let Some(si) = self.get_applicable_index_info(source, info.key) {
            return self.is_related_to_ex(r, si.value, info.value, RF_BOTH, is);
        }
        if is & IS_SOURCE == 0
            && (r.relation != Relation::StrictSubtype || self.object_flags(source).intersects(ObjectFlags::FRESH_LITERAL))
            && self.is_object_type_with_inferable_index(source)
        {
            return self.members_related_to_index_info(r, source, info, is);
        }
        FALSE
    }

    /// `isObjectTypeWithInferableIndex`.
    pub(crate) fn is_object_type_with_inferable_index(&mut self, t: TypeId) -> bool {
        if self.flags(t).intersects(TypeFlags::INTERSECTION) {
            let members = self.ty(t).types().to_vec();
            return members.into_iter().all(|m| self.is_object_type_with_inferable_index(m));
        }
        if let Some(s) = self.ty(t).symbol {
            let flags = self.symbols.get(s).flags;
            if flags.intersects(SymbolFlags::OBJECT_LITERAL | SymbolFlags::TYPE_LITERAL | SymbolFlags::ENUM | SymbolFlags::VALUE_MODULE)
                && !flags.intersects(SymbolFlags::CLASS)
                && !self.type_has_call_or_construct_signatures(t)
            {
                return true;
            }
        }
        self.object_flags(t).intersects(ObjectFlags::JS_LITERAL | ObjectFlags::OBJECT_REST_TYPE)
    }

    /// `membersRelatedToIndexInfo`.
    fn members_related_to_index_info(&mut self, r: &mut Relater, source: TypeId, info: &IndexInfo, is: u8) -> Ternary {
        let mut result = TRUE;
        let props = if self.flags(source).intersects(TypeFlags::INTERSECTION) {
            self.get_properties_of_union_or_intersection_type(source)
        } else {
            self.get_properties_of_object_type(source)
        };
        for p in props {
            let key = self.literal_type_from_property(p, TypeFlags::STRING_OR_NUMBER_LITERAL | TypeFlags::UNIQUE_ES_SYMBOL);
            if !self.is_applicable_index_type(key, info.key) {
                continue;
            }
            let pt = self.get_non_missing_type_of_symbol(p);
            let t =
                if self.flags(pt).intersects(TypeFlags::UNDEFINED) || info.key == self.number || !self.symbols.get(p).flags.intersects(SymbolFlags::OPTIONAL) {
                    pt
                } else {
                    self.get_type_with_facts(pt, TypeFacts::NE_UNDEFINED)
                };
            let related = self.is_related_to_ex(r, t, info.value, RF_BOTH, is);
            if related == FALSE {
                return FALSE;
            }
            result &= related;
        }
        for si in self.index_infos_of_type(source) {
            if self.is_applicable_index_type(si.key, info.key) {
                let related = self.is_related_to_ex(r, si.value, info.value, RF_BOTH, is);
                if related == FALSE {
                    return FALSE;
                }
                result &= related;
            }
        }
        result
    }

    /// `indexSignaturesIdenticalTo`.
    fn index_signatures_identical_to(&mut self, r: &mut Relater, source: TypeId, target: TypeId) -> Ternary {
        let si = self.index_infos_of_type(source);
        let ti = self.index_infos_of_type(target);
        if si.len() != ti.len() {
            return FALSE;
        }
        for t in &ti {
            let Some(s) = self.get_index_info_of_type(source, t.key) else { return FALSE };
            if self.is_related_to(r, s.value, t.value, RF_BOTH) == FALSE || s.readonly != t.readonly {
                return FALSE;
            }
        }
        TRUE
    }

    // ------------------------------------------------------------ variance

    /// `getVariances`: arrays and tuples are covariant by declaration.
    pub(crate) fn get_variances(&mut self, target: TypeId) -> Vec<VarianceFlags> {
        if Some(target) == self.global_array_target(false)
            || Some(target) == self.global_array_target(true)
            || self.object_flags(target).intersects(ObjectFlags::TUPLE)
        {
            return vec![VarianceFlags::COVARIANT];
        }
        let Some(sym) = self.ty(target).symbol else { return Vec::new() };
        let params = self.interface_type_parameters(target);
        self.get_variances_worker(sym, params)
    }

    /// `getAliasVariances`.
    pub(crate) fn get_alias_variances(&mut self, sym: SymbolId) -> Vec<VarianceFlags> {
        let params = self.links(sym).type_parameters.clone();
        self.get_variances_worker(sym, params)
    }

    /// `getVariancesWorker`: each type parameter's variance, measured by
    /// relating instantiations over marker types, or empty while the same
    /// generic type is already being measured.
    fn get_variances_worker(&mut self, sym: SymbolId, params: Vec<TypeId>) -> Vec<VarianceFlags> {
        if let Some(v) = self.relation_caches.variances.get(&sym) {
            return v.clone();
        }
        let stack_index = self.relation_caches.variance_stack.iter().position(|(s, _)| *s == sym);
        match stack_index {
            None => {
                let save_resolution_start = self.resolution_start;
                if self.relation_caches.variance_stack.is_empty() {
                    self.resolution_start = self.resolving.len();
                }
                self.relation_caches.variance_stack.push((sym, params.clone()));
                let mut variances = Vec::with_capacity(params.len());
                for &tp in &params {
                    let variance = match self.type_parameter_variance_modifiers(tp) {
                        (true, true) => VarianceFlags::INVARIANT,
                        (true, false) => VarianceFlags::COVARIANT,
                        (false, true) => VarianceFlags::CONTRAVARIANT,
                        (false, false) => self.measure_variance(sym, tp),
                    };
                    if self.relation_caches.variances.get(&sym).is_some_and(|v| !v.is_empty()) {
                        break;
                    }
                    variances.push(variance);
                }
                if self.relation_caches.variances.get(&sym).is_none_or(Vec::is_empty) {
                    self.relation_caches.variances.insert(sym, variances);
                }
                self.relation_caches.variance_stack.pop();
                self.resolution_start = save_resolution_start;
            }
            Some(index) => {
                // A circularity: restart from the generic type with the
                // smallest symbol in the circular region, so the answer does
                // not depend on where the circle was entered.
                let mut min = index;
                for i in index + 1..self.relation_caches.variance_stack.len() {
                    let (a, b) = (self.relation_caches.variance_stack[i].0, self.relation_caches.variance_stack[min].0);
                    if self.compare_symbols(Some(a), Some(b)) == std::cmp::Ordering::Less {
                        min = i;
                    }
                }
                if min > index {
                    let saved = std::mem::take(&mut self.relation_caches.variance_stack);
                    let (s, p) = saved[min].clone();
                    self.get_variances_worker(s, p);
                    self.relation_caches.variance_stack = saved;
                }
                if self.relation_caches.variances.get(&sym).is_none_or(Vec::is_empty) {
                    self.relation_caches.variances.insert(sym, Vec::new());
                }
            }
        }
        self.relation_caches.variances.get(&sym).cloned().unwrap_or_default()
    }

    /// One type parameter's variance, from instantiations over the markers.
    fn measure_variance(&mut self, sym: SymbolId, tp: TypeId) -> VarianceFlags {
        let save = self.relation_caches.reliability_flags;
        self.relation_caches.reliability_flags = 0;
        let (sup, sub, other) = (self.marker_super(), self.marker_sub(), self.marker_other());
        let with_super = self.create_marker_type(sym, tp, sup);
        let with_sub = self.create_marker_type(sym, tp, sub);
        let mut v = VarianceFlags::INVARIANT;
        if self.is_type_assignable_to(with_sub, with_super) {
            v |= VarianceFlags::COVARIANT;
        }
        if self.is_type_assignable_to(with_super, with_sub) {
            v |= VarianceFlags::CONTRAVARIANT;
        }
        if v == VarianceFlags::BIVARIANT {
            let with_other = self.create_marker_type(sym, tp, other);
            if self.is_type_assignable_to(with_other, with_super) {
                v = VarianceFlags::INDEPENDENT;
            }
        }
        if self.relation_caches.reliability_flags & RR_REPORTS_UNMEASURABLE != 0 {
            v |= VarianceFlags::UNMEASURABLE;
        }
        if self.relation_caches.reliability_flags & RR_REPORTS_UNRELIABLE != 0 {
            v |= VarianceFlags::UNRELIABLE;
        }
        self.relation_caches.reliability_flags = save;
        v
    }

    /// `in` and `out` on a type parameter's declarations.
    fn type_parameter_variance_modifiers(&self, tp: TypeId) -> (bool, bool) {
        let Some(s) = self.ty(tp).symbol else { return (false, false) };
        let mut out = (false, false);
        for d in &self.symbols.get(s).declarations {
            if let oxc_ast::AstKind::TSTypeParameter(p) = self.kind(*d) {
                out.0 |= p.out;
                out.1 |= p.r#in;
            }
        }
        out
    }

    /// `createMarkerType`.
    fn create_marker_type(&mut self, sym: SymbolId, source: TypeId, target: TypeId) -> TypeId {
        let m = self.mapper(Mapper::Array { sources: vec![source], targets: vec![target] });
        let declared = self.get_declared_type_of_symbol(sym);
        if declared == self.error {
            return declared;
        }
        let result = if self.symbols.get(sym).flags.intersects(SymbolFlags::TYPE_ALIAS) {
            let params = self.links(sym).type_parameters.clone();
            let args: Vec<TypeId> = params.iter().map(|p| self.instantiate_type(*p, Some(m))).collect();
            self.get_type_alias_instantiation(sym, args)
        } else {
            let params = self.interface_type_parameters(declared);
            let args: Vec<TypeId> = params.iter().map(|p| self.instantiate_type(*p, Some(m))).collect();
            self.create_type_reference(declared, args)
        };
        self.relation_caches.marker_types.insert(result);
        result
    }

    fn marker(&mut self, index: usize) -> TypeId {
        if let Some(t) = self.markers[index] {
            return t;
        }
        let t = self.add(Type::new(TypeFlags::TYPE_PARAMETER, TypeData::TypeParameter { constraint: None, is_this: false, target: None, mapper: None }));
        self.markers[index] = Some(t);
        t
    }

    /// `markerSuperType`.
    fn marker_super(&mut self) -> TypeId {
        self.marker(0)
    }

    /// `markerSubType`, constrained to the super marker.
    fn marker_sub(&mut self) -> TypeId {
        let fresh = self.markers[1].is_none();
        let sub = self.marker(1);
        if fresh {
            let sup = self.marker_super();
            if let TypeData::TypeParameter { constraint, .. } = &mut self.types[sub.0 as usize].data {
                *constraint = Some(sup);
            }
        }
        sub
    }

    /// `markerOtherType`.
    fn marker_other(&mut self) -> TypeId {
        self.marker(2)
    }

    /// What `reportUnreliableMapper` and `reportUnmeasurableMapper` do to a
    /// type parameter: nothing, except to note that a marker was reached.
    pub(crate) fn report_marker(&mut self, t: TypeId, unmeasurable: bool) -> TypeId {
        if self.markers.contains(&Some(t)) {
            self.relation_caches.reliability_flags |= if unmeasurable { RR_REPORTS_UNMEASURABLE } else { RR_REPORTS_UNRELIABLE };
        }
        t
    }
}
