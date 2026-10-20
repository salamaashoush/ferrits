//! What makes a type generic, and what a generic type is known to be:
//! `getGenericObjectFlags`, `getBaseConstraintOfType` with its circularity
//! guard, `getConstraintOfType` and `getApparentType`.

use rustc_hash::FxHashMap;

use crate::checker::Checker;
use crate::conditional::ConditionalRoot;
use crate::mapper::Mapper;
use crate::types::*;

#[derive(Clone, Default)]
pub(crate) struct PrintTypeParameterNames {
    pub(crate) by_type: FxHashMap<TypeId, String>,
    pub(crate) texts: rustc_hash::FxHashSet<String>,
    pub(crate) next_count: FxHashMap<String, usize>,
}

/// What `visitAndTransformType` counts nesting by: a conditional type's
/// root, an anonymous type's symbol, a mapped type's declaration.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum PrintIdentity {
    Conditional(u32),
    Symbol(crate::symbol::SymbolId),
    Mapped(crate::symbol::Decl),
}

#[derive(Default)]
pub(crate) struct GenericCaches {
    base_constraints: FxHashMap<TypeId, TypeId>,
    resolving: Vec<TypeId>,
    pub(crate) restrictive_parameters: FxHashMap<TypeId, TypeId>,
    pub(crate) restrictive_instantiations: FxHashMap<TypeId, TypeId>,
    pub(crate) permissive_instantiations: FxHashMap<TypeId, TypeId>,
    pub(crate) index_types: FxHashMap<(TypeId, bool), TypeId>,
    pub(crate) indexed_access: FxHashMap<(TypeId, TypeId, u32, Option<Alias>), TypeId>,
    pub(crate) template_literals: FxHashMap<(Vec<String>, Vec<TypeId>), TypeId>,
    pub(crate) string_mappings: FxHashMap<(crate::symbol::SymbolId, TypeId), TypeId>,
    pub(crate) substitutions: FxHashMap<(TypeId, TypeId), TypeId>,
    pub(crate) roots: Vec<ConditionalRoot>,
    pub(crate) conditional: FxHashMap<TypeId, crate::conditional::ConditionalLinks>,
    pub(crate) mapped: FxHashMap<TypeId, crate::mapped::MappedLinks>,
    pub(crate) mapped_by_decl: FxHashMap<crate::symbol::Decl, TypeId>,
    pub(crate) conditional_constraint_depth: u32,
    pub(crate) properties_types: FxHashMap<(TypeId, TypeFlags, bool), TypeId>,
    simplified: FxHashMap<(TypeId, bool), TypeId>,
    /// The conditional types whose extends clause is being printed.
    pub(crate) printing_infer: Vec<u32>,
    /// How deep each anonymous type's symbol or conditional root is in the
    /// type being printed.
    pub(crate) print_depths: FxHashMap<PrintIdentity, u32>,
    /// `approximateLength` of the type being printed.
    pub(crate) print_length: usize,
    /// Set while reusing a written annotation that turns out not to be
    /// reusable where the type is printed.
    pub(crate) reuse_failed: bool,
    /// The parameters and type parameters of the signatures being printed,
    /// innermost last, which names inside them see (`enterNewScope`'s fake
    /// scope).
    pub(crate) print_fake_scopes: Vec<Vec<(String, crate::symbol::SymbolId)>>,
    /// The mapper of the innermost instantiated signature being printed: a
    /// written type parameter it maps elsewhere is not the type printed.
    pub(crate) print_mapper: Option<crate::mapper::MapperId>,
    /// `typeParameterNames`, `typeParameterNamesByText` and
    /// `typeParameterNamesByTextNextNameCount`: the names type parameters
    /// print with, scoped to the signature being printed.
    pub(crate) print_tp_names: PrintTypeParameterNames,
    /// The node a type is printed for, which decides how far its names are
    /// qualified.
    pub(crate) print_enclosing: Option<(crate::symbol::FileId, oxc_syntax::node::NodeId)>,
    /// `reverseMappedStack`: the reverse mapped properties being printed.
    pub(crate) reverse_mapped_stack: Vec<crate::symbol::SymbolId>,
}

impl Checker<'_> {
    /// `isGenericObjectType`.
    pub(crate) fn is_generic_object_type(&mut self, t: TypeId) -> bool {
        self.generic_object_flags(t).0
    }

    /// `isGenericIndexType`.
    pub(crate) fn is_generic_index_type(&mut self, t: TypeId) -> bool {
        self.generic_object_flags(t).1
    }

    /// `isGenericType`.
    pub(crate) fn is_generic_type(&mut self, t: TypeId) -> bool {
        let (o, i) = self.generic_object_flags(t);
        o || i
    }

    /// `getGenericObjectFlags`: whether a type is a generic object type and
    /// whether it is a generic index type.
    fn generic_object_flags(&mut self, t: TypeId) -> (bool, bool) {
        let f = self.flags(t);
        if f.intersects(TypeFlags::UNION_OR_INTERSECTION) {
            let members = self.ty(t).types().to_vec();
            let mut out = (false, false);
            for m in members {
                let (o, i) = self.generic_object_flags(m);
                out.0 |= o;
                out.1 |= i;
            }
            return out;
        }
        if let TypeData::Substitution { base, constraint } = self.ty(t).data {
            let (a, b) = self.generic_object_flags(base);
            let (c, d) = self.generic_object_flags(constraint);
            return (a || c, b || d);
        }
        let object = f.intersects(TypeFlags::INSTANTIABLE_NON_PRIMITIVE) || self.is_generic_mapped_type(t) || self.is_generic_tuple_type(t);
        let index = f.intersects(TypeFlags::INSTANTIABLE_NON_PRIMITIVE | TypeFlags::INDEX) || self.is_generic_string_like_type(t);
        (object, index)
    }

    /// `isGenericTupleType`: a tuple with a variadic element.
    pub(crate) fn is_generic_tuple_type(&self, t: TypeId) -> bool {
        let TypeData::Object(ObjectKind::Reference { target, .. }) = &self.ty(t).data else { return false };
        matches!(&self.ty(*target).data, TypeData::Object(ObjectKind::TupleTarget { element_flags, .. }) if element_flags.iter().any(|e| e.intersects(ElementFlags::VARIADIC)))
    }

    /// `isGenericStringLikeType`.
    pub(crate) fn is_generic_string_like_type(&mut self, t: TypeId) -> bool {
        self.flags(t).intersects(TypeFlags::TEMPLATE_LITERAL | TypeFlags::STRING_MAPPING) && !self.is_pattern_literal_type(t)
    }

    /// `isPatternLiteralPlaceholderType`.
    pub(crate) fn is_pattern_literal_placeholder_type(&mut self, t: TypeId) -> bool {
        if self.flags(t).intersects(TypeFlags::INTERSECTION) {
            let members = self.ty(t).types().to_vec();
            let mut seen = false;
            for s in members {
                if self.flags(s).intersects(TypeFlags::LITERAL | TypeFlags::NULLABLE) || self.is_pattern_literal_placeholder_type(s) {
                    seen = true;
                } else if !self.flags(s).intersects(TypeFlags::OBJECT) {
                    return false;
                }
            }
            return seen;
        }
        self.flags(t).intersects(TypeFlags::ANY | TypeFlags::STRING | TypeFlags::NUMBER | TypeFlags::BIG_INT) || self.is_pattern_literal_type(t)
    }

    /// `isPatternLiteralType`.
    pub(crate) fn is_pattern_literal_type(&mut self, t: TypeId) -> bool {
        match self.ty(t).data.clone() {
            TypeData::TemplateLiteral { types, .. } => types.into_iter().all(|x| self.is_pattern_literal_placeholder_type(x)),
            TypeData::StringMapping { target, .. } => self.is_pattern_literal_placeholder_type(target),
            _ => false,
        }
    }

    // ------------------------------------------------------- constraints

    /// `getBaseConstraintOfType`.
    /// `getBaseConstraintOrType`.
    pub(crate) fn base_constraint_or_type(&mut self, t: TypeId) -> TypeId {
        self.base_constraint_of_type(t).unwrap_or(t)
    }

    pub fn base_constraint_of_type(&mut self, t: TypeId) -> Option<TypeId> {
        let f = self.flags(t);
        if f.intersects(
            TypeFlags::INSTANTIABLE_NON_PRIMITIVE
                | TypeFlags::UNION_OR_INTERSECTION
                | TypeFlags::TEMPLATE_LITERAL
                | TypeFlags::STRING_MAPPING
                | TypeFlags::INDEX,
        ) || self.is_generic_tuple_type(t)
        {
            let c = self.resolved_base_constraint(t, &mut Vec::new());
            if c != self.no_constraint && c != self.circular_constraint {
                return Some(c);
            }
        }
        None
    }

    /// `getResolvedBaseConstraint`. Past ten levels a constraint whose
    /// recursion identity is already on the stack is not explored, which is
    /// what stops a recursive conditional type's constraint from expanding
    /// forever.
    fn resolved_base_constraint(&mut self, t: TypeId, stack: &mut Vec<u64>) -> TypeId {
        if let Some(c) = self.generic.base_constraints.get(&t) {
            return *c;
        }
        if self.generic.resolving.contains(&t) {
            return self.circular_constraint;
        }
        self.generic.resolving.push(t);
        let identity = self.recursion_identity(t);
        let constraint = if stack.len() < 10 || (stack.len() < 50 && !stack.contains(&identity)) {
            let simplified = self.get_simplified_type(t, false);
            stack.push(identity);
            let c = self.compute_base_constraint(simplified, stack);
            stack.pop();
            c
        } else {
            None
        };
        self.generic.resolving.pop();
        let c = constraint.unwrap_or(self.no_constraint);
        self.generic.base_constraints.entry(t).or_insert(c);
        c
    }

    fn next_base_constraint(&mut self, t: Option<TypeId>, stack: &mut Vec<u64>) -> Option<TypeId> {
        let t = t?;
        let c = self.resolved_base_constraint(t, stack);
        if c == self.no_constraint || c == self.circular_constraint { None } else { Some(c) }
    }

    /// `computeBaseConstraint`.
    fn compute_base_constraint(&mut self, t: TypeId, stack: &mut Vec<u64>) -> Option<TypeId> {
        let f = self.flags(t);
        if f.intersects(TypeFlags::TYPE_PARAMETER) {
            let c = self.constraint_of_type_parameter(t);
            if matches!(self.ty(t).data, TypeData::TypeParameter { is_this: true, .. }) {
                return c;
            }
            return self.next_base_constraint(c, stack);
        }
        if f.intersects(TypeFlags::UNION_OR_INTERSECTION) {
            let types = self.ty(t).types().to_vec();
            let mut constraints = Vec::with_capacity(types.len());
            let mut different = false;
            for &s in &types {
                match self.next_base_constraint(Some(s), stack) {
                    Some(c) => {
                        if c != s {
                            different = true;
                        }
                        constraints.push(c);
                    }
                    None => different = true,
                }
            }
            if !different {
                return Some(t);
            }
            if f.intersects(TypeFlags::UNION) && constraints.len() == types.len() {
                return Some(self.get_union_type(&constraints));
            }
            if f.intersects(TypeFlags::INTERSECTION) && !constraints.is_empty() {
                return Some(self.get_intersection_type(&constraints, None));
            }
            return None;
        }
        match self.ty(t).data.clone() {
            TypeData::Index { target } => {
                if self.is_generic_mapped_type(target)
                    && self.name_type_from_mapped_type(target).is_some()
                    && !self.is_mapped_type_with_keyof_constraint_declaration(target)
                {
                    let keys = self.index_type_for_mapped_type(target, false);
                    return self.next_base_constraint(Some(keys), stack);
                }
                Some(self.string_number_symbol)
            }
            TypeData::TemplateLiteral { texts, types } => {
                let mut constraints = Vec::with_capacity(types.len());
                for s in &types {
                    if let Some(c) = self.next_base_constraint(Some(*s), stack) {
                        constraints.push(c);
                    }
                }
                if constraints.len() == types.len() { Some(self.get_template_literal_type(texts, constraints)) } else { Some(self.string) }
            }
            TypeData::StringMapping { symbol, target } => {
                let c = self.next_base_constraint(Some(target), stack);
                match c {
                    Some(c) if c != target => Some(self.get_string_mapping_type(symbol, c)),
                    _ => Some(self.string),
                }
            }
            TypeData::IndexedAccess { object, index, access_flags } => {
                if self.is_mapped_type_generic_indexed_access(t) {
                    let s = self.substitute_indexed_mapped_type(object, index);
                    return self.next_base_constraint(Some(s), stack);
                }
                let base_object = self.next_base_constraint(Some(object), stack)?;
                let base_index = self.next_base_constraint(Some(index), stack)?;
                let access = self.get_indexed_access_type_or_undefined_ex(base_object, base_index, access_flags, None, None);
                self.next_base_constraint(access, stack)
            }
            TypeData::Conditional { .. } => {
                if self.generic.conditional_constraint_depth >= 100 {
                    return None;
                }
                self.generic.conditional_constraint_depth += 1;
                let c = self.constraint_from_conditional_type(t);
                self.generic.conditional_constraint_depth -= 1;
                self.next_base_constraint(Some(c), stack)
            }
            TypeData::Substitution { .. } => {
                let s = self.substitution_intersection(t);
                self.next_base_constraint(Some(s), stack)
            }
            _ => Some(t),
        }
    }

    /// `getRecursionIdentity`: what instantiations of one origin share, so a
    /// recursion through them can be seen.
    pub(crate) fn recursion_identity(&mut self, t: TypeId) -> u64 {
        let t = self.recursion_identity_target(t);
        let (flags, object_flags, symbol) = {
            let ty = self.ty(t);
            (ty.flags, ty.object_flags, ty.symbol)
        };
        let mapped_decl = match &self.ty(t).data {
            TypeData::Object(ObjectKind::Mapped { decl, .. }) => Some(*decl),
            _ => None,
        };
        let reference_target = match &self.ty(t).data {
            TypeData::Object(ObjectKind::Reference { target, .. }) => Some(*target),
            _ => None,
        };
        let conditional_root = match &self.ty(t).data {
            TypeData::Conditional { root, .. } => Some(*root),
            _ => None,
        };
        const SYMBOL: u64 = 0;
        const TUPLE: u64 = 1;
        const ROOT: u64 = 2;
        const TYPE: u64 = 3;
        const MAPPED: u64 = 4;
        const NODE: u64 = 5;
        let tag = |kind: u64, id: u32| (u64::from(id) << 3) | kind;
        if flags.intersects(TypeFlags::OBJECT) && !object_flags.intersects(ObjectFlags::OBJECT_LITERAL | ObjectFlags::ARRAY_LITERAL) {
            // A deferred reference is tracked by its node, which is finer
            // than its target: each one written has a node of its own.
            if let Some(node) = self.deferred_reference_node(t) {
                return (((u64::from(node.file) << 32) | u64::from(node.node.index() as u32)) << 3) | NODE;
            }
            let class_static = object_flags.intersects(ObjectFlags::ANONYMOUS)
                && symbol.is_some_and(|s| self.symbols.get(s).flags.intersects(crate::symbol::SymbolFlags::CLASS));
            if let Some(s) = symbol
                && !class_static
            {
                return tag(SYMBOL, s.0);
            }
            // A mapped type is named by the symbol of its declaration in
            // `tsc`, which is one per declaration.
            if let Some(decl) = mapped_decl {
                return (((u64::from(decl.file) << 32) | u64::from(decl.node.index() as u32)) << 3) | MAPPED;
            }
            if let Some(target) = reference_target
                && self.is_tuple_type(t)
            {
                return tag(TUPLE, target.0);
            }
        }
        if flags.intersects(TypeFlags::TYPE_PARAMETER)
            && let Some(s) = symbol
        {
            return tag(SYMBOL, s.0);
        }
        if let Some(root) = conditional_root {
            return tag(ROOT, root);
        }
        tag(TYPE, t.0)
    }

    fn recursion_identity_target(&mut self, t: TypeId) -> TypeId {
        if let TypeData::IndexedAccess { object, .. } = self.ty(t).data {
            return self.recursion_identity_target(object);
        }
        if self.object_flags(t).contains(ObjectFlags::MAPPED | ObjectFlags::INSTANTIATED) {
            let target = self.modifiers_type_from_mapped_type(t);
            if self.ty(target).symbol.is_some()
                || (self.flags(target).intersects(TypeFlags::INTERSECTION) && self.ty(target).types().iter().any(|m| self.ty(*m).symbol.is_some()))
            {
                return self.recursion_identity_target(target);
            }
        }
        t
    }

    fn has_matching_recursion_identity(&mut self, t: TypeId, identity: u64) -> bool {
        if self.flags(t).intersects(TypeFlags::INTERSECTION) {
            let members = self.ty(t).types().to_vec();
            return members.into_iter().any(|m| self.has_matching_recursion_identity(m, identity));
        }
        self.recursion_identity(t) == identity
    }

    /// `isDeeplyNestedType`: `max` occurrences of a type's recursion
    /// identity on the stack, each a newer instantiation than the last.
    pub(crate) fn is_deeply_nested_type(&mut self, t: TypeId, stack: &[TypeId], max: usize) -> bool {
        if stack.len() < max {
            return false;
        }
        if self.flags(t).intersects(TypeFlags::INTERSECTION) {
            let members = self.ty(t).types().to_vec();
            return members.into_iter().any(|m| self.is_deeply_nested_type(m, stack, max));
        }
        let identity = self.recursion_identity(t);
        let mut count = 0;
        let mut last = 0;
        for s in stack {
            if self.has_matching_recursion_identity(*s, identity) {
                if s.0 >= last {
                    count += 1;
                    if count >= max {
                        return true;
                    }
                }
                last = s.0;
            }
        }
        false
    }

    /// `getConstraintOfType`.
    pub(crate) fn constraint_of_type(&mut self, t: TypeId) -> Option<TypeId> {
        let f = self.flags(t);
        if f.intersects(TypeFlags::TYPE_PARAMETER) {
            return self.constraint_of_type_parameter(t);
        }
        if f.intersects(TypeFlags::INDEXED_ACCESS) {
            return self.constraint_of_indexed_access(t);
        }
        if f.intersects(TypeFlags::CONDITIONAL) {
            return self.constraint_of_conditional_type(t);
        }
        self.base_constraint_of_type(t)
    }

    pub(crate) fn has_non_circular_base_constraint(&mut self, t: TypeId) -> bool {
        self.resolved_base_constraint(t, &mut Vec::new()) != self.circular_constraint
    }

    fn constraint_of_indexed_access(&mut self, t: TypeId) -> Option<TypeId> {
        if !self.has_non_circular_base_constraint(t) {
            return None;
        }
        let TypeData::IndexedAccess { object, index, access_flags } = self.ty(t).data else { return None };
        if self.is_mapped_type_generic_indexed_access(t) {
            return Some(self.substitute_indexed_mapped_type(object, index));
        }
        if let Some(ic) = self.simplified_type_or_constraint(index)
            && ic != index
            && let Some(x) = self.get_indexed_access_type_or_undefined_ex(object, ic, access_flags, None, None)
        {
            return Some(x);
        }
        if let Some(oc) = self.simplified_type_or_constraint(object)
            && oc != object
        {
            return self.get_indexed_access_type_or_undefined_ex(oc, index, access_flags, None, None);
        }
        None
    }

    pub(crate) fn simplified_type_or_constraint(&mut self, t: TypeId) -> Option<TypeId> {
        let s = self.get_simplified_type(t, false);
        if s != t { Some(s) } else { self.constraint_of_type(t) }
    }

    pub(crate) fn constraint_of_conditional_type(&mut self, t: TypeId) -> Option<TypeId> {
        if self.has_non_circular_base_constraint(t) { Some(self.constraint_from_conditional_type(t)) } else { None }
    }

    /// `getSimplifiedType`: an indexed access or conditional type in a
    /// simpler form where one exists.
    pub(crate) fn get_simplified_type(&mut self, t: TypeId, writing: bool) -> TypeId {
        let f = self.flags(t);
        if f.intersects(TypeFlags::INDEXED_ACCESS) {
            return self.simplified_indexed_access_type(t, writing);
        }
        if f.intersects(TypeFlags::CONDITIONAL) {
            return self.simplified_conditional_type(t, writing);
        }
        t
    }

    fn simplified_indexed_access_type(&mut self, t: TypeId, writing: bool) -> TypeId {
        let key = (t, writing);
        if let Some(c) = self.generic.simplified.get(&key) {
            return if *c == self.circular_constraint { t } else { *c };
        }
        self.generic.simplified.insert(key, t);
        let mut result = self.simplified_indexed_access_type_worker(t, writing);
        if result != t {
            result = self.remove_type_from(result, t);
            self.generic.simplified.insert(key, result);
        }
        result
    }

    fn remove_type_from(&mut self, t: TypeId, target: TypeId) -> TypeId {
        if !self.flags(t).intersects(TypeFlags::UNION) {
            return if t == target { self.never } else { t };
        }
        self.filter_type(t, |_, x| x != target)
    }

    fn simplified_indexed_access_type_worker(&mut self, t: TypeId, writing: bool) -> TypeId {
        let TypeData::IndexedAccess { object, index, .. } = self.ty(t).data else { return t };
        let object_type = self.get_simplified_type(object, writing);
        let index_type = self.get_simplified_type(index, writing);
        if self.flags(index_type).intersects(TypeFlags::UNION) {
            let members = self.ty(index_type).types().to_vec();
            let types: Vec<TypeId> = members
                .into_iter()
                .map(|m| {
                    let x = self.get_indexed_access_type(object_type, m);
                    self.get_simplified_type(x, writing)
                })
                .collect();
            return if writing { self.get_intersection_type(&types, None) } else { self.get_union_type(&types) };
        }
        if !self.flags(index_type).intersects(TypeFlags::INSTANTIABLE)
            && let Some(d) = self.distribute_index_over_object_type(object_type, index_type, writing)
        {
            return d;
        }
        if self.is_generic_mapped_type(object_type) && !self.mapped_type_name_type_is_remapping(object_type) {
            let s = self.substitute_indexed_mapped_type(object_type, index);
            return self.map_type(s, |c, x| c.get_simplified_type(x, writing));
        }
        t
    }

    /// `distributeIndexOverObjectType`: `(T | U)[K]` as `T[K] | U[K]`
    /// (an intersection when writing), `(T & U)[K]` as `T[K] & U[K]`.
    pub(crate) fn distribute_index_over_object_type(&mut self, object: TypeId, index: TypeId, writing: bool) -> Option<TypeId> {
        let of = self.flags(object);
        if !(of.intersects(TypeFlags::UNION) || (of.intersects(TypeFlags::INTERSECTION) && !self.should_defer_index_type(object))) {
            return None;
        }
        let members = self.ty(object).types().to_vec();
        let types: Vec<TypeId> = members
            .into_iter()
            .map(|m| {
                let x = self.get_indexed_access_type(m, index);
                self.get_simplified_type(x, writing)
            })
            .collect();
        Some(if of.intersects(TypeFlags::INTERSECTION) || writing { self.get_intersection_type(&types, None) } else { self.get_union_type(&types) })
    }

    fn simplified_conditional_type(&mut self, t: TypeId, writing: bool) -> TypeId {
        let TypeData::Conditional { check, extends, .. } = self.ty(t).data else { return t };
        let true_type = self.true_type_from_conditional_type(t);
        let false_type = self.false_type_from_conditional_type(t);
        let actual_check = self.actual_type_variable(check);
        if self.flags(false_type).intersects(TypeFlags::NEVER) && self.actual_type_variable(true_type) == actual_check {
            let check_r = self.restrictive_instantiation(check);
            let extends_r = self.restrictive_instantiation(extends);
            if self.flags(check).intersects(TypeFlags::ANY) || self.is_type_assignable_to(check_r, extends_r) {
                return self.get_simplified_type(true_type, writing);
            } else if self.is_intersection_empty(check, extends) {
                return self.never;
            }
        } else if self.flags(true_type).intersects(TypeFlags::NEVER) && self.actual_type_variable(false_type) == actual_check {
            let check_r = self.restrictive_instantiation(check);
            let extends_r = self.restrictive_instantiation(extends);
            if !self.flags(check).intersects(TypeFlags::ANY) && self.is_type_assignable_to(check_r, extends_r) {
                return self.never;
            } else if self.flags(check).intersects(TypeFlags::ANY) || self.is_intersection_empty(check, extends) {
                return self.get_simplified_type(false_type, writing);
            }
        }
        t
    }

    fn is_intersection_empty(&mut self, a: TypeId, b: TypeId) -> bool {
        let i = self.get_intersection_type(&[a, b], None);
        let u = self.get_union_type(&[i, self.never]);
        self.flags(u).intersects(TypeFlags::NEVER)
    }

    pub(crate) fn substitution_intersection(&mut self, t: TypeId) -> TypeId {
        let TypeData::Substitution { base, constraint } = self.ty(t).data else { return t };
        if self.flags(constraint).intersects(TypeFlags::UNKNOWN) {
            return base;
        }
        self.get_intersection_type(&[constraint, base], None)
    }

    /// `getSubstitutionType`.
    pub(crate) fn get_substitution_type(&mut self, base: TypeId, constraint: TypeId) -> TypeId {
        if self.flags(constraint).intersects(TypeFlags::ANY_OR_UNKNOWN) || constraint == base || self.flags(base).intersects(TypeFlags::ANY) {
            return base;
        }
        if let Some(t) = self.generic.substitutions.get(&(base, constraint)) {
            return *t;
        }
        let mut ty = Type::new(TypeFlags::SUBSTITUTION, TypeData::Substitution { base, constraint });
        ty.symbol = self.ty(base).symbol;
        let t = self.add(ty);
        self.generic.substitutions.insert((base, constraint), t);
        t
    }

    /// `getNoInferType`: `NoInfer<T>` is `T` that inference does not look
    /// into, a substitution with an `unknown` constraint.
    pub(crate) fn get_no_infer_type(&mut self, t: TypeId) -> TypeId {
        if !self.is_no_infer_target_type(t) {
            return t;
        }
        if let Some(s) = self.generic.substitutions.get(&(t, self.unknown)) {
            return *s;
        }
        let mut ty = Type::new(TypeFlags::SUBSTITUTION, TypeData::Substitution { base: t, constraint: self.unknown });
        ty.symbol = self.ty(t).symbol;
        let s = self.add(ty);
        self.generic.substitutions.insert((t, self.unknown), s);
        s
    }

    fn is_no_infer_target_type(&mut self, t: TypeId) -> bool {
        let f = self.flags(t);
        if f.intersects(TypeFlags::UNION_OR_INTERSECTION) {
            return self.ty(t).types().to_vec().into_iter().any(|m| self.is_no_infer_target_type(m));
        }
        if let TypeData::Substitution { base, constraint } = self.ty(t).data {
            return !self.flags(constraint).intersects(TypeFlags::UNKNOWN) && self.is_no_infer_target_type(base);
        }
        (f.intersects(TypeFlags::OBJECT) && !self.is_empty_anonymous_object_type(t))
            || (f.intersects(TypeFlags::INSTANTIABLE) && !f.intersects(TypeFlags::SUBSTITUTION) && !self.is_pattern_literal_type(t))
    }

    /// `getActualTypeVariable`.
    pub(crate) fn actual_type_variable(&mut self, t: TypeId) -> TypeId {
        match self.ty(t).data {
            TypeData::Substitution { base, .. } => self.actual_type_variable(base),
            TypeData::IndexedAccess { object, index, .. } => {
                let (o, i) = (self.actual_type_variable(object), self.actual_type_variable(index));
                if o == object && i == index { t } else { self.get_indexed_access_type(o, i) }
            }
            _ => t,
        }
    }

    /// `getReducedType`. Intersections reduced to `never` by conflicting
    /// discriminants are not detected yet, so this is the type itself.
    pub(crate) fn get_reduced_type(&mut self, t: TypeId) -> TypeId {
        t
    }

    // --------------------------------------------- restrictive, permissive

    pub(crate) fn restrictive_type_parameter(&mut self, t: TypeId) -> TypeId {
        let has_constraint = match &self.ty(t).data {
            TypeData::TypeParameter { constraint: Some(c), .. } => *c != self.no_constraint,
            _ => self.constraint_of_type_parameter(t).is_some(),
        };
        if !has_constraint {
            return t;
        }
        if let Some(r) = self.generic.restrictive_parameters.get(&t) {
            return *r;
        }
        let mut ty =
            Type::new(TypeFlags::TYPE_PARAMETER, TypeData::TypeParameter { constraint: Some(self.no_constraint), is_this: false, target: None, mapper: None });
        ty.symbol = self.ty(t).symbol;
        let r = self.add(ty);
        self.generic.restrictive_parameters.insert(t, r);
        r
    }

    /// `getPermissiveInstantiation`.
    pub(crate) fn permissive_instantiation(&mut self, t: TypeId) -> TypeId {
        if self.flags(t).intersects(TypeFlags::PRIMITIVE | TypeFlags::ANY_OR_UNKNOWN | TypeFlags::NEVER) {
            return t;
        }
        if let Some(r) = self.generic.permissive_instantiations.get(&t) {
            return *r;
        }
        let m = self.mapper(Mapper::Permissive);
        let r = self.instantiate_type(t, Some(m));
        self.generic.permissive_instantiations.insert(t, r);
        r
    }

    /// `getRestrictiveInstantiation`.
    pub(crate) fn restrictive_instantiation(&mut self, t: TypeId) -> TypeId {
        if self.flags(t).intersects(TypeFlags::PRIMITIVE | TypeFlags::ANY_OR_UNKNOWN | TypeFlags::NEVER) {
            return t;
        }
        if let Some(r) = self.generic.restrictive_instantiations.get(&t) {
            return *r;
        }
        let m = self.mapper(Mapper::Restrictive);
        let r = self.instantiate_type(t, Some(m));
        self.generic.restrictive_instantiations.insert(t, r);
        self.generic.restrictive_instantiations.insert(r, r);
        r
    }

    // ----------------------------------------------------- apparent type

    /// `getApparentType`.
    pub fn apparent_type(&mut self, t: TypeId) -> TypeId {
        let original = t;
        let t = if self.flags(t).intersects(TypeFlags::INSTANTIABLE) { self.base_constraint_of_type(t).unwrap_or(self.unknown) } else { t };
        if self.object_flags(t).intersects(ObjectFlags::MAPPED) {
            return self.apparent_type_of_mapped_type(t);
        }
        let _ = original;
        let f = self.flags(t);
        let wrapper = if f.intersects(TypeFlags::STRING_LIKE) {
            Some("String")
        } else if f.intersects(TypeFlags::NUMBER_LIKE) {
            Some("Number")
        } else if f.intersects(TypeFlags::BIG_INT_LIKE) {
            Some("BigInt")
        } else if f.intersects(TypeFlags::BOOLEAN_LIKE) {
            Some("Boolean")
        } else if f.intersects(TypeFlags::ES_SYMBOL_LIKE) {
            Some("Symbol")
        } else {
            None
        };
        if let Some(w) = wrapper {
            return self.global_type(w).unwrap_or(self.empty_object);
        }
        if f.intersects(TypeFlags::NON_PRIMITIVE) {
            return self.empty_object;
        }
        if f.intersects(TypeFlags::INDEX) {
            return self.string_number_symbol;
        }
        t
    }

    /// `getReducedApparentType`.
    pub(crate) fn reduced_apparent_type(&mut self, t: TypeId) -> TypeId {
        let r = self.get_reduced_type(t);
        let a = self.apparent_type(r);
        self.get_reduced_type(a)
    }
}
