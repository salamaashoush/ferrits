//! `TypeFacts`: what a test can learn about a value of a type, the basis of
//! every truthiness, `typeof` and nullish rule in `tsc` (`getTypeFacts`,
//! `getTypeWithFacts`, `getNonNullableType`).

use crate::checker::{Checker, UnionReduction};
use crate::flags::flags;
use crate::types::*;

flags! {
    TypeFacts: u32 {
        NONE = 0;
        TYPEOF_EQ_STRING = 1 << 0;
        TYPEOF_EQ_NUMBER = 1 << 1;
        TYPEOF_EQ_BIGINT = 1 << 2;
        TYPEOF_EQ_BOOLEAN = 1 << 3;
        TYPEOF_EQ_SYMBOL = 1 << 4;
        TYPEOF_EQ_OBJECT = 1 << 5;
        TYPEOF_EQ_FUNCTION = 1 << 6;
        TYPEOF_EQ_HOST_OBJECT = 1 << 7;
        TYPEOF_NE_STRING = 1 << 8;
        TYPEOF_NE_NUMBER = 1 << 9;
        TYPEOF_NE_BIGINT = 1 << 10;
        TYPEOF_NE_BOOLEAN = 1 << 11;
        TYPEOF_NE_SYMBOL = 1 << 12;
        TYPEOF_NE_OBJECT = 1 << 13;
        TYPEOF_NE_FUNCTION = 1 << 14;
        TYPEOF_NE_HOST_OBJECT = 1 << 15;
        EQ_UNDEFINED = 1 << 16;
        EQ_NULL = 1 << 17;
        EQ_UNDEFINED_OR_NULL = 1 << 18;
        NE_UNDEFINED = 1 << 19;
        NE_NULL = 1 << 20;
        NE_UNDEFINED_OR_NULL = 1 << 21;
        TRUTHY = 1 << 22;
        FALSY = 1 << 23;
        IS_UNDEFINED = 1 << 24;
        IS_NULL = 1 << 25;
        IS_UNDEFINED_OR_NULL = (1 << 24) | (1 << 25);
        ALL = (1 << 27) - 1;
    }
}

const fn f(bits: u32) -> TypeFacts {
    TypeFacts(bits)
}

const TYPEOF_NE_ALL_BUT_STRING: u32 = (1 << 9) | (1 << 10) | (1 << 11) | (1 << 12) | (1 << 13) | (1 << 14) | (1 << 15);
const NE_NULLISH: u32 = (1 << 19) | (1 << 20) | (1 << 21);

const BASE_STRING_STRICT: TypeFacts = f((1 << 0) | TYPEOF_NE_ALL_BUT_STRING | NE_NULLISH);
const BASE_NUMBER_STRICT: TypeFacts = f((1 << 1) | (1 << 8) | (1 << 10) | (1 << 11) | (1 << 12) | (1 << 13) | (1 << 14) | (1 << 15) | NE_NULLISH);
const BASE_BIGINT_STRICT: TypeFacts = f((1 << 2) | (1 << 8) | (1 << 9) | (1 << 11) | (1 << 12) | (1 << 13) | (1 << 14) | (1 << 15) | NE_NULLISH);
const BASE_BOOLEAN_STRICT: TypeFacts = f((1 << 3) | (1 << 8) | (1 << 9) | (1 << 10) | (1 << 12) | (1 << 13) | (1 << 14) | (1 << 15) | NE_NULLISH);
const SYMBOL_STRICT: TypeFacts = f((1 << 4) | (1 << 8) | (1 << 9) | (1 << 10) | (1 << 11) | (1 << 13) | (1 << 14) | (1 << 15) | NE_NULLISH | (1 << 22));
const OBJECT_STRICT: TypeFacts = f((1 << 5) | (1 << 7) | (1 << 8) | (1 << 9) | (1 << 10) | (1 << 11) | (1 << 12) | (1 << 14) | NE_NULLISH | (1 << 22));
const FUNCTION_STRICT: TypeFacts = f((1 << 6) | (1 << 7) | (1 << 8) | (1 << 9) | (1 << 10) | (1 << 11) | (1 << 12) | (1 << 13) | NE_NULLISH | (1 << 22));
const VOID_FACTS: TypeFacts = f((1 << 8) | (1 << 9) | (1 << 10) | (1 << 11) | (1 << 12) | (1 << 13) | (1 << 14) | (1 << 15) | (1 << 16) | (1 << 18) | (1 << 20) | (1 << 23));
const UNDEFINED_FACTS: TypeFacts = f(VOID_FACTS.0 | (1 << 24));
const NULL_FACTS: TypeFacts = f((1 << 5) | (1 << 8) | (1 << 9) | (1 << 10) | (1 << 11) | (1 << 12) | (1 << 14) | (1 << 15) | (1 << 17) | (1 << 18) | (1 << 19) | (1 << 23) | (1 << 25));
const EMPTY_OBJECT_STRICT: TypeFacts = f(TypeFacts::ALL.0 & !((1 << 16) | (1 << 17) | (1 << 18) | (1 << 24) | (1 << 25)));
const UNKNOWN_FACTS: TypeFacts = f(TypeFacts::ALL.0 & !((1 << 24) | (1 << 25)));
const OR_FACTS_MASK: TypeFacts = f((1 << 6) | (1 << 13));

impl Checker<'_> {
    pub fn get_type_facts(&mut self, t: TypeId, mask: TypeFacts) -> TypeFacts {
        self.type_facts_worker(t, mask) & mask
    }

    pub fn has_type_facts(&mut self, t: TypeId, mask: TypeFacts) -> bool {
        !self.get_type_facts(t, mask).is_empty()
    }

    fn type_facts_worker(&mut self, t: TypeId, needs: TypeFacts) -> TypeFacts {
        let mut t = t;
        if self.flags(t).intersects(TypeFlags::INTERSECTION | TypeFlags::INSTANTIABLE) {
            t = self.base_constraint_of_type(t).unwrap_or(self.unknown);
        }
        let flags = self.flags(t);
        let truthy = TypeFacts::TRUTHY;
        let falsy = TypeFacts::FALSY;
        if flags.intersects(TypeFlags::STRING | TypeFlags::STRING_MAPPING) {
            return BASE_STRING_STRICT | truthy | falsy;
        }
        if flags.intersects(TypeFlags::STRING_LITERAL | TypeFlags::TEMPLATE_LITERAL) {
            let empty = matches!(&self.ty(t).data, TypeData::Literal { value: Literal::Str(s), .. } if s.is_empty());
            return BASE_STRING_STRICT | if empty { falsy } else { truthy };
        }
        if flags.intersects(TypeFlags::NUMBER | TypeFlags::ENUM) {
            return BASE_NUMBER_STRICT | truthy | falsy;
        }
        if flags.intersects(TypeFlags::NUMBER_LITERAL) {
            let zero = matches!(&self.ty(t).data, TypeData::Literal { value, .. } if value.as_num() == Some(0.0));
            return BASE_NUMBER_STRICT | if zero { falsy } else { truthy };
        }
        if flags.intersects(TypeFlags::BIG_INT) {
            return BASE_BIGINT_STRICT | truthy | falsy;
        }
        if flags.intersects(TypeFlags::BIG_INT_LITERAL) {
            let zero = matches!(&self.ty(t).data, TypeData::Literal { value: Literal::BigInt(s), .. } if s == "0" || s == "-0");
            return BASE_BIGINT_STRICT | if zero { falsy } else { truthy };
        }
        if flags.intersects(TypeFlags::BOOLEAN) {
            return BASE_BOOLEAN_STRICT | truthy | falsy;
        }
        if flags.intersects(TypeFlags::BOOLEAN_LIKE) {
            let is_false = t == self.false_ || t == self.false_fresh;
            return BASE_BOOLEAN_STRICT | if is_false { falsy } else { truthy };
        }
        if flags.intersects(TypeFlags::OBJECT) {
            let possible = EMPTY_OBJECT_STRICT | FUNCTION_STRICT | OBJECT_STRICT;
            if (needs & possible).is_empty() {
                return TypeFacts::NONE;
            }
            if self.object_flags(t).intersects(ObjectFlags::ANONYMOUS) && self.is_empty_object_type(t) {
                return EMPTY_OBJECT_STRICT;
            }
            if self.is_function_object_type(t) {
                return FUNCTION_STRICT;
            }
            return OBJECT_STRICT;
        }
        if flags.intersects(TypeFlags::VOID) {
            return VOID_FACTS;
        }
        if flags.intersects(TypeFlags::UNDEFINED) {
            return UNDEFINED_FACTS;
        }
        if flags.intersects(TypeFlags::NULL) {
            return NULL_FACTS;
        }
        if flags.intersects(TypeFlags::ES_SYMBOL_LIKE) {
            return SYMBOL_STRICT;
        }
        if flags.intersects(TypeFlags::NON_PRIMITIVE) {
            return OBJECT_STRICT;
        }
        if flags.intersects(TypeFlags::NEVER) {
            return TypeFacts::NONE;
        }
        if flags.intersects(TypeFlags::UNION) {
            let members = self.ty(t).types().to_vec();
            let mut out = TypeFacts::NONE;
            for m in members {
                out |= self.type_facts_worker(m, needs);
            }
            return out;
        }
        if flags.intersects(TypeFlags::INTERSECTION) {
            let members = self.ty(t).types().to_vec();
            let ignore_objects = members.iter().any(|m| self.flags(*m).intersects(TypeFlags::PRIMITIVE));
            let wrapped = ignore_objects
                && self.options.string_objects
                && members.iter().any(|m| self.flags(*m).intersects(TypeFlags::STRING_LIKE))
                && members.iter().any(|m| self.flags(*m).intersects(TypeFlags::OBJECT) && !self.is_empty_object_type(*m));
            let mut ored = TypeFacts::NONE;
            let mut anded = TypeFacts::ALL;
            for m in members {
                if ignore_objects && self.flags(m).intersects(TypeFlags::OBJECT) {
                    continue;
                }
                let x = self.type_facts_worker(m, needs);
                ored |= x;
                anded = anded & x;
            }
            let facts = (ored & OR_FACTS_MASK) | (anded & !OR_FACTS_MASK);
            // A `String` object under `string & L` is either value.
            return if wrapped { facts | OBJECT_STRICT } else { facts };
        }
        UNKNOWN_FACTS
    }

    /// `isEmptyObjectType`.
    pub fn is_empty_object_type(&mut self, t: TypeId) -> bool {
        let f = self.flags(t);
        if f.intersects(TypeFlags::OBJECT) {
            if t == self.any_function_type {
                return false;
            }
            if self.is_generic_mapped_type(t) {
                return false;
            }
            let r = self.resolve_structured_type_members(t);
            return r.properties.is_empty() && r.call_signatures.is_empty() && r.construct_signatures.is_empty() && r.index_infos.is_empty();
        }
        if f.intersects(TypeFlags::NON_PRIMITIVE) {
            return true;
        }
        if f.intersects(TypeFlags::UNION) {
            return self.ty(t).types().to_vec().into_iter().any(|m| self.is_empty_object_type(m));
        }
        if f.intersects(TypeFlags::INTERSECTION) {
            return self.ty(t).types().to_vec().into_iter().all(|m| self.is_empty_object_type(m));
        }
        false
    }

    /// `filterType`: the constituents that pass, the origin kept where it can
    /// be.
    pub fn filter_type(&mut self, t: TypeId, mut keep: impl FnMut(&mut Self, TypeId) -> bool) -> TypeId {
        if self.flags(t).intersects(TypeFlags::UNION) {
            let types = self.ty(t).types().to_vec();
            let mut filtered = Vec::new();
            for m in &types {
                if keep(self, *m) {
                    filtered.push(*m);
                }
            }
            if filtered.len() == types.len() {
                return t;
            }
            let object_flags = self.object_flags(t) & (ObjectFlags::PRIMITIVE_UNION | ObjectFlags::CONTAINS_INTERSECTIONS);
            return self.get_union_type_from_sorted_list(filtered, object_flags, None, None);
        }
        if self.flags(t).intersects(TypeFlags::NEVER) || keep(self, t) { t } else { self.never }
    }

    /// `mapType`: each constituent of a union through `f`, the union's
    /// origin where it has one; `never` is left alone.
    pub fn map_type(&mut self, t: TypeId, mut f: impl FnMut(&mut Self, TypeId) -> TypeId) -> TypeId {
        self.map_type_ex(t, &mut f, false)
    }

    /// `mapTypeEx` where `f` may answer nothing for a constituent, which
    /// drops it; nothing at all where every constituent was dropped.
    pub(crate) fn map_type_opt(&mut self, t: TypeId, f: &mut dyn FnMut(&mut Self, TypeId) -> Option<TypeId>, no_reductions: bool) -> Option<TypeId> {
        if self.flags(t).intersects(TypeFlags::NEVER) {
            return Some(t);
        }
        if !self.flags(t).intersects(TypeFlags::UNION) {
            return f(self, t);
        }
        let types = match &self.ty(t).data {
            TypeData::Union { origin: Some(o), .. } if self.flags(*o).intersects(TypeFlags::UNION) => self.ty(*o).types().to_vec(),
            _ => self.ty(t).types().to_vec(),
        };
        let mut out = Vec::with_capacity(types.len());
        let mut changed = false;
        for m in types {
            let x = if self.flags(m).intersects(TypeFlags::UNION) { self.map_type_opt(m, f, no_reductions) } else { f(self, m) };
            changed |= x != Some(m);
            out.extend(x);
        }
        if !changed {
            return Some(t);
        }
        if out.is_empty() {
            return None;
        }
        Some(self.get_union_type_ex(&out, if no_reductions { UnionReduction::None } else { UnionReduction::Literal }, None, None))
    }

    /// `mapTypeEx`.
    pub(crate) fn map_type_ex(&mut self, t: TypeId, f: &mut dyn FnMut(&mut Self, TypeId) -> TypeId, no_reductions: bool) -> TypeId {
        if self.flags(t).intersects(TypeFlags::NEVER) {
            return t;
        }
        if !self.flags(t).intersects(TypeFlags::UNION) {
            return f(self, t);
        }
        let types = match &self.ty(t).data {
            TypeData::Union { origin: Some(o), .. } if self.flags(*o).intersects(TypeFlags::UNION) => self.ty(*o).types().to_vec(),
            _ => self.ty(t).types().to_vec(),
        };
        let mut out = Vec::with_capacity(types.len());
        let mut changed = false;
        for m in types {
            let x = if self.flags(m).intersects(TypeFlags::UNION) { self.map_type_ex(m, f, no_reductions) } else { f(self, m) };
            changed |= x != m;
            out.push(x);
        }
        if !changed {
            return t;
        }
        self.get_union_type_ex(&out, if no_reductions { UnionReduction::None } else { UnionReduction::Literal }, None, None)
    }

    pub fn get_type_with_facts(&mut self, t: TypeId, include: TypeFacts) -> TypeId {
        self.filter_type(t, |c, m| c.has_type_facts(m, include))
    }

    /// `getAdjustedTypeWithFacts` under `strictNullChecks`.
    pub fn get_adjusted_type_with_facts(&mut self, t: TypeId, facts: TypeFacts) -> TypeId {
        let source = if self.flags(t).intersects(TypeFlags::UNKNOWN) { self.unknown_union() } else { t };
        let mut reduced = self.get_type_with_facts(source, facts);
        if reduced == self.unknown_union() {
            reduced = self.unknown;
        }
        if facts == TypeFacts::NE_UNDEFINED_OR_NULL || facts == TypeFacts::TRUTHY {
            return self.map_type(reduced, |c, m| {
                if c.has_type_facts(m, TypeFacts::EQ_UNDEFINED_OR_NULL) { c.global_non_nullable(m) } else { m }
            });
        }
        reduced
    }

    /// `{} | null | undefined`, what `unknown` is narrowed as.
    pub(crate) fn unknown_union(&mut self) -> TypeId {
        self.get_union_type(&[self.empty_object, self.null, self.undefined])
    }

    /// `NonNullable<T>`, from the lib where it has it.
    fn global_non_nullable(&mut self, t: TypeId) -> TypeId {
        match self.global_symbol("NonNullable") {
            Some(s) if self.symbols.get(s).flags.intersects(crate::symbol::SymbolFlags::TYPE_ALIAS) => {
                self.type_reference_to_symbol(s, vec![t])
            }
            _ => self.get_intersection_type(&[t, self.empty_object], None),
        }
    }

    pub fn get_non_nullable_type(&mut self, t: TypeId) -> TypeId {
        self.get_adjusted_type_with_facts(t, TypeFacts::NE_UNDEFINED_OR_NULL)
    }

    pub fn remove_definitely_falsy_types(&mut self, t: TypeId) -> TypeId {
        self.filter_type(t, |c, m| c.has_type_facts(m, TypeFacts::TRUTHY))
    }

    pub fn extract_definitely_falsy_types(&mut self, t: TypeId) -> TypeId {
        self.map_type(t, |c, m| c.definitely_falsy_part(m))
    }

    fn definitely_falsy_part(&mut self, t: TypeId) -> TypeId {
        let flags = self.flags(t);
        if flags.intersects(TypeFlags::STRING) {
            return self.get_literal_type(Literal::Str(String::new()));
        }
        if flags.intersects(TypeFlags::NUMBER) {
            return self.get_literal_type(Literal::num(0.0));
        }
        if flags.intersects(TypeFlags::BIG_INT) {
            return self.get_literal_type(Literal::BigInt("0".into()));
        }
        let falsy_literal = match &self.ty(t).data {
            TypeData::Literal { value: Literal::Str(s), .. } => s.is_empty(),
            TypeData::Literal { value: Literal::Num(_), .. } => matches!(&self.ty(t).data, TypeData::Literal { value, .. } if value.as_num() == Some(0.0)),
            TypeData::Literal { value: Literal::BigInt(s), .. } => s == "0",
            _ => false,
        };
        if t == self.false_
            || t == self.false_fresh
            || flags.intersects(TypeFlags::VOID | TypeFlags::UNDEFINED | TypeFlags::NULL | TypeFlags::ANY_OR_UNKNOWN)
            || falsy_literal
        {
            return t;
        }
        self.never
    }
}
