//! A signature's parameters by position, a rest parameter's tuple spread
//! out: `getParameterCount`, `getTypeAtPosition`, `getRestTypeAtPosition`
//! and `applyToParameterTypes` from `relater.go` and `inference.go`.

use crate::checker::Checker;
use crate::types::*;

impl Checker<'_> {
    fn rest_parameter_type(&mut self, s: SignatureId) -> Option<TypeId> {
        let sig = self.signature(s).clone();
        if !sig.has_rest || sig.parameters.is_empty() {
            return None;
        }
        Some(self.get_type_of_symbol(*sig.parameters.last().expect("a rest parameter")))
    }

    fn tuple_target_shape(&self, t: TypeId) -> Option<(Vec<ElementFlags>, usize, bool)> {
        let TypeData::Object(ObjectKind::Reference { target, .. }) = &self.ty(t).data else { return None };
        match &self.ty(*target).data {
            TypeData::Object(ObjectKind::TupleTarget { element_flags, fixed_length, readonly, .. }) => Some((element_flags.clone(), *fixed_length, *readonly)),
            _ => None,
        }
    }

    /// `getParameterCount`.
    pub(crate) fn parameter_count(&mut self, s: SignatureId) -> usize {
        let length = self.signature(s).parameters.len();
        if let Some(rest) = self.rest_parameter_type(s)
            && let Some((flags, fixed, _)) = self.tuple_target_shape(rest)
        {
            let variable = flags.iter().any(|f| f.intersects(ElementFlags::VARIABLE));
            return length + fixed - if variable { 0 } else { 1 };
        }
        length
    }

    /// `getMinArgumentCount`, without the trailing `void` relaxation.
    pub(crate) fn min_argument_count(&mut self, s: SignatureId) -> usize {
        if let Some(rest) = self.rest_parameter_type(s)
            && let Some((flags, fixed, _)) = self.tuple_target_shape(rest)
        {
            let required = flags.iter().position(|f| !f.intersects(ElementFlags::REQUIRED)).unwrap_or(fixed);
            if required > 0 {
                return self.signature(s).parameters.len() - 1 + required;
            }
        }
        self.signature(s).min_argument_count
    }

    /// `getEffectiveRestType`.
    pub(crate) fn effective_rest_type(&mut self, s: SignatureId) -> Option<TypeId> {
        let rest = self.rest_parameter_type(s)?;
        match self.tuple_target_shape(rest) {
            None => Some(if self.flags(rest).intersects(TypeFlags::ANY) { self.any_array_type } else { rest }),
            Some((flags, fixed, _)) if flags.iter().any(|f| f.intersects(ElementFlags::VARIABLE)) => Some(self.slice_tuple_type(rest, fixed)),
            Some(_) => None,
        }
    }

    /// `sliceTupleType` from `index` to the end.
    fn slice_tuple_type(&mut self, t: TypeId, index: usize) -> TypeId {
        let TypeData::Object(ObjectKind::Reference { target, args }) = self.ty(t).data.clone() else { return t };
        let TypeData::Object(ObjectKind::TupleTarget { element_flags, readonly, labels, .. }) = self.ty(target).data.clone() else { return t };
        if index == 0 {
            return t;
        }
        if index >= args.len() {
            return self.create_tuple_type(Vec::new(), Vec::new(), readonly, Vec::new());
        }
        self.create_tuple_type(args[index..].to_vec(), element_flags[index..].to_vec(), readonly, labels.get(index..).map(<[_]>::to_vec).unwrap_or_default())
    }

    /// `getTypeAtPosition`.
    pub(crate) fn type_at_position(&mut self, s: SignatureId, pos: usize) -> TypeId {
        self.try_type_at_position(s, pos).unwrap_or(self.any)
    }

    /// `tryGetTypeAtPosition`.
    pub(crate) fn try_type_at_position(&mut self, s: SignatureId, pos: usize) -> Option<TypeId> {
        let sig = self.signature(s).clone();
        let param_count = sig.parameters.len() - usize::from(sig.has_rest);
        if pos < param_count {
            return Some(self.get_type_of_symbol(sig.parameters[pos]));
        }
        if sig.has_rest {
            let rest = self.get_type_of_symbol(sig.parameters[param_count]);
            let index = pos - param_count;
            let in_range = match self.tuple_target_shape(rest) {
                None => true,
                Some((flags, fixed, _)) => flags.iter().any(|f| f.intersects(ElementFlags::VARIABLE)) || index < fixed,
            };
            if in_range {
                let i = self.get_literal_type(Literal::num(index as f64));
                return Some(self.get_indexed_access_type(rest, i));
            }
        }
        None
    }

    /// `getRestTypeAtPosition`: the parameters from `pos` on as a tuple.
    pub(crate) fn rest_type_at_position(&mut self, s: SignatureId, pos: usize, readonly: bool) -> TypeId {
        let count = self.parameter_count(s);
        let min = self.min_argument_count(s);
        let rest = self.effective_rest_type(s);
        if let Some(r) = rest
            && pos + 1 >= count
        {
            if pos + 1 == count {
                return r;
            }
            let e = self.get_indexed_access_type(r, self.number);
            return self.create_array_type(e, false);
        }
        if count <= pos {
            return self.create_tuple_type(Vec::new(), Vec::new(), readonly, Vec::new());
        }
        let length = count - pos;
        let mut types = Vec::with_capacity(length);
        let mut flags = Vec::with_capacity(length);
        for i in 0..length {
            match rest {
                Some(r) if i == length - 1 => {
                    types.push(r);
                    flags.push(ElementFlags::VARIADIC);
                }
                _ => {
                    types.push(self.type_at_position(s, i + pos));
                    flags.push(if i + pos < min { ElementFlags::REQUIRED } else { ElementFlags::OPTIONAL });
                }
            }
        }
        self.create_tuple_type(types, flags, readonly, Vec::new())
    }

    /// `applyToParameterTypes`, collected as source and target pairs.
    pub(crate) fn parameter_type_pairs(&mut self, source: SignatureId, target: SignatureId) -> Vec<(TypeId, TypeId)> {
        let source_count = self.parameter_count(source);
        let target_count = self.parameter_count(target);
        let source_rest = self.effective_rest_type(source);
        let target_rest = self.effective_rest_type(target);
        let target_non_rest = if target_rest.is_some() { target_count - 1 } else { target_count };
        let param_count = if source_rest.is_none() { source_count.min(target_non_rest) } else { target_non_rest };
        let mut out = Vec::with_capacity(param_count + 1);
        for i in 0..param_count {
            out.push((self.type_at_position(source, i), self.type_at_position(target, i)));
        }
        if let Some(tr) = target_rest {
            out.push((self.rest_type_at_position(source, param_count, false), tr));
        }
        out
    }
}
