//! Array and tuple references: `isArrayType`, `isTupleType` and the rest of
//! the predicates `checker.go` keeps beside `createTupleType`.

use crate::checker::Checker;
use crate::types::*;

/// A tuple target's shape (`TupleType`).
pub(crate) struct TupleInfo {
    pub element_flags: Vec<ElementFlags>,
    pub min_length: usize,
    pub fixed_length: usize,
    pub readonly: bool,
    pub combined_flags: ElementFlags,
}

impl Checker<'_> {
    /// `globalArrayType` or `globalReadonlyArrayType`. A target nothing has
    /// declared yet has no reference to it either.
    pub(crate) fn global_array_target(&self, readonly: bool) -> Option<TypeId> {
        let s = self.global_symbol(if readonly { "ReadonlyArray" } else { "Array" })?;
        self.links.get(&s).and_then(|l| l.declared)
    }

    pub(crate) fn reference_target(&self, t: TypeId) -> Option<TypeId> {
        match &self.ty(t).data {
            TypeData::Object(ObjectKind::Reference { target, .. }) => Some(*target),
            _ => None,
        }
    }

    /// `isArrayType`.
    pub(crate) fn is_array_type(&self, t: TypeId) -> bool {
        self.reference_target(t).is_some_and(|target| Some(target) == self.global_array_target(false) || Some(target) == self.global_array_target(true))
    }

    /// `isReadonlyArrayType`.
    pub(crate) fn is_readonly_array_type(&self, t: TypeId) -> bool {
        self.reference_target(t).is_some_and(|target| Some(target) == self.global_array_target(true))
    }

    /// `isTupleType`.
    pub(crate) fn is_tuple_type(&self, t: TypeId) -> bool {
        self.reference_target(t).is_some_and(|target| matches!(self.ty(target).data, TypeData::Object(ObjectKind::TupleTarget { .. })))
    }

    /// `TargetTupleType`.
    pub(crate) fn tuple_info(&self, t: TypeId) -> Option<TupleInfo> {
        let target = self.reference_target(t)?;
        match &self.ty(target).data {
            TypeData::Object(ObjectKind::TupleTarget { element_flags, min_length, fixed_length, readonly, .. }) => Some(TupleInfo {
                combined_flags: element_flags.iter().fold(ElementFlags::NONE, |a, f| a | *f),
                element_flags: element_flags.clone(),
                min_length: *min_length,
                fixed_length: *fixed_length,
                readonly: *readonly,
            }),
            _ => None,
        }
    }

    /// `isMutableTupleType`.
    pub(crate) fn is_mutable_tuple_type(&self, t: TypeId) -> bool {
        self.tuple_info(t).is_some_and(|i| !i.readonly)
    }

    /// `isSingleElementGenericTupleType`.
    pub(crate) fn is_single_element_generic_tuple_type(&self, t: TypeId) -> bool {
        self.is_generic_tuple_type(t) && self.tuple_info(t).is_some_and(|i| i.element_flags.len() == 1)
    }

    /// `isArrayOrTupleType`.
    pub(crate) fn is_array_or_tuple_type(&self, t: TypeId) -> bool {
        self.is_array_type(t) || self.is_tuple_type(t)
    }

    /// `isMutableArrayOrTuple`.
    pub(crate) fn is_mutable_array_or_tuple(&self, t: TypeId) -> bool {
        (self.is_array_type(t) && !self.is_readonly_array_type(t)) || self.is_mutable_tuple_type(t)
    }

    /// `getTypeReferenceArity`.
    pub(crate) fn type_reference_arity(&self, t: TypeId) -> usize {
        self.reference_target(t).map_or(0, |target| self.interface_type_parameters(target).len())
    }

    /// `getElementTypes`.
    pub(crate) fn element_types(&self, t: TypeId) -> Vec<TypeId> {
        let args = self.type_arguments(t);
        let arity = self.type_reference_arity(t);
        if args.len() == arity { args } else { args[..arity.min(args.len())].to_vec() }
    }

    /// `getTypeArguments`.
    pub(crate) fn type_arguments(&self, t: TypeId) -> Vec<TypeId> {
        match &self.ty(t).data {
            TypeData::Object(ObjectKind::Reference { args, .. }) => args.clone(),
            _ => Vec::new(),
        }
    }

    /// `getKnownKeysOfTupleType`.
    pub(crate) fn known_keys_of_tuple_type(&mut self, t: TypeId) -> TypeId {
        let Some(info) = self.tuple_info(t) else { return self.never };
        let mut keys: Vec<TypeId> = (0..info.fixed_length).map(|i| self.get_literal_type(Literal::Str(i.to_string()))).collect();
        let array = match self.global_array_target(info.readonly) {
            Some(a) => self.get_index_type(a),
            None => self.never,
        };
        keys.push(array);
        self.get_union_type(&keys)
    }

    /// `sliceTupleType`: the elements from `index` to `end_skip` before the
    /// end.
    pub(crate) fn slice_tuple_type(&mut self, t: TypeId, index: usize, end_skip: isize) -> TypeId {
        let Some(info) = self.tuple_info(t) else { return t };
        let end = (self.type_reference_arity(t) as isize - end_skip.max(0)).max(0) as usize;
        if index > info.fixed_length {
            return match self.rest_array_type_of_tuple_type(t) {
                Some(r) => r,
                None => self.create_tuple_type(Vec::new(), Vec::new(), false, Vec::new()),
            };
        }
        if index >= end {
            return self.create_tuple_type(Vec::new(), Vec::new(), false, Vec::new());
        }
        let args = self.type_arguments(t)[index..end].to_vec();
        self.create_tuple_type(args, info.element_flags[index..end].to_vec(), false, Vec::new())
    }

    /// `getElementTypeOfSliceOfTupleType`.
    pub(crate) fn element_type_of_slice_of_tuple_type(&mut self, t: TypeId, index: usize, end_skip: usize, writing: bool, no_reductions: bool) -> Option<TypeId> {
        let info = self.tuple_info(t)?;
        let length = self.type_reference_arity(t).checked_sub(end_skip)?;
        if index >= length {
            return None;
        }
        let args = self.type_arguments(t);
        let mut elements = Vec::with_capacity(length - index);
        for (i, &e) in args.iter().enumerate().take(length).skip(index) {
            elements.push(if info.element_flags[i].intersects(ElementFlags::VARIADIC) { self.get_indexed_access_type(e, self.number) } else { e });
        }
        if writing {
            return Some(self.get_intersection_type(&elements, None));
        }
        let reduction = if no_reductions { crate::checker::UnionReduction::None } else { crate::checker::UnionReduction::Literal };
        Some(self.get_union_type_ex(&elements, reduction, None, None))
    }

    /// `getRestArrayTypeOfTupleType`.
    pub(crate) fn rest_array_type_of_tuple_type(&mut self, t: TypeId) -> Option<TypeId> {
        let fixed = self.tuple_info(t)?.fixed_length;
        let rest = self.element_type_of_slice_of_tuple_type(t, fixed, 0, false, false)?;
        Some(self.create_array_type(rest, false))
    }

    /// `isEmptyArrayLiteralType`: `[]` under `strictNullChecks`, whose
    /// element is the implicit `never`.
    pub(crate) fn is_empty_array_literal_type(&self, t: TypeId) -> bool {
        self.is_array_type(t) && self.type_arguments(t).first() == Some(&self.implicit_never)
    }
}

/// `getStartElementCount`.
pub(crate) fn start_element_count(info: &TupleInfo, flags: ElementFlags) -> usize {
    info.element_flags.iter().position(|f| !f.intersects(flags)).unwrap_or(info.element_flags.len())
}

/// `getEndElementCount`.
pub(crate) fn end_element_count(info: &TupleInfo, flags: ElementFlags) -> usize {
    info.element_flags.iter().rev().position(|f| !f.intersects(flags)).unwrap_or(info.element_flags.len())
}
