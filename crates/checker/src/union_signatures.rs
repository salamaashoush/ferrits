//! `resolveUnionTypeMembers` and `resolveIntersectionTypeMembers`: the call
//! and construct signatures and the index signatures of a union or an
//! intersection, the properties of which are synthesised one name at a
//! time elsewhere.

use crate::checker::{Checker, UnionReduction};
use crate::mapper::{Mapper, MapperId};
use crate::relater::{FALSE, Relation, TRUE, Ternary};
use crate::symbol::{Symbol, SymbolFlags, SymbolId};
use crate::types::*;

impl Checker<'_> {
    /// `resolveUnionTypeMembers`.
    pub(crate) fn resolve_union_type_members(&mut self, types: &[TypeId]) -> Resolved {
        let function = self.global_type("Function");
        let call_lists: Vec<Vec<SignatureId>> =
            types.iter().map(|t| if Some(*t) == function { vec![self.unknown_signature] } else { self.get_signatures_of_type(*t, false) }).collect();
        let call_signatures = self.get_union_signatures(&call_lists);
        let construct_lists: Vec<Vec<SignatureId>> = types.iter().map(|t| self.get_signatures_of_type(*t, true)).collect();
        let construct_signatures = self.get_union_signatures(&construct_lists);
        let index_infos = self.get_union_index_infos(types);
        Resolved { properties: Vec::new(), call_signatures, construct_signatures, index_infos }
    }

    /// `resolveIntersectionTypeMembers`. A mixin constructor's construct
    /// signature is dropped and its instance type mixed into the others'.
    pub(crate) fn resolve_intersection_type_members(&mut self, types: &[TypeId]) -> Resolved {
        let (mixin_flags, mixin_count) = self.find_mixins(types);
        let mut call_signatures = Vec::new();
        let mut construct_signatures = Vec::new();
        let mut index_infos: Vec<IndexInfo> = Vec::new();
        for (i, &t) in types.iter().enumerate() {
            if !mixin_flags[i] {
                let mut signatures = self.get_signatures_of_type(t, true);
                if !signatures.is_empty() && mixin_count > 0 {
                    signatures = signatures
                        .into_iter()
                        .map(|s| {
                            let ret = self.return_type_of_signature(s);
                            let mixed = self.include_mixin_type(ret, types, &mixin_flags, i);
                            let mut clone = self.signature(s).clone();
                            clone.resolved_return = Some(mixed);
                            self.add_signature(clone)
                        })
                        .collect();
                }
                self.append_signatures(&mut construct_signatures, signatures);
            }
            let calls = self.get_signatures_of_type(t, false);
            self.append_signatures(&mut call_signatures, calls);
            for info in self.index_infos_of_type(t) {
                self.append_index_info(&mut index_infos, info, false);
            }
        }
        Resolved { properties: Vec::new(), call_signatures, construct_signatures, index_infos }
    }

    /// `getUnionSignatures`: the signatures every member has, matched by
    /// their parameters and their return types united; where only one
    /// member is overloaded, its overloads each combined with the others.
    fn get_union_signatures(&mut self, lists: &[Vec<SignatureId>]) -> Vec<SignatureId> {
        let mut result: Vec<SignatureId> = Vec::new();
        let mut index_with_length_over_one = 0;
        let mut count_length_over_one = 0;
        for (i, list) in lists.iter().enumerate() {
            if list.is_empty() {
                return Vec::new();
            }
            if list.len() > 1 {
                index_with_length_over_one = i;
                count_length_over_one += 1;
            }
            for &signature in list {
                if !result.is_empty() && self.find_matching_signature(&result.clone(), signature, false, false, true).is_some() {
                    continue;
                }
                let Some(union_signatures) = self.find_matching_signatures(lists, signature, i) else { continue };
                let mut s = signature;
                if union_signatures.len() > 1 {
                    let this_parameter = self.signature(signature).this_parameter;
                    let first_this = union_signatures.iter().find_map(|x| self.signature(*x).this_parameter);
                    let this_parameter = match first_this {
                        Some(first) => {
                            let this_parameters: Vec<SymbolId> = union_signatures.iter().filter_map(|x| self.signature(*x).this_parameter).collect();
                            let this_types: Vec<TypeId> = this_parameters.into_iter().map(|p| self.get_type_of_symbol(p)).collect();
                            let this_type = self.get_intersection_type(&this_types, None);
                            Some(self.create_symbol_with_type(first, this_type))
                        }
                        None => this_parameter,
                    };
                    s = self.create_union_signature(&union_signatures);
                    self.signatures[s.0 as usize].this_parameter = this_parameter;
                }
                result.push(s);
            }
        }
        if result.is_empty() && count_length_over_one <= 1 {
            let master = lists[index_with_length_over_one].clone();
            let mut results: Option<Vec<SignatureId>> = Some(master.clone());
            for list in lists {
                if *list == master {
                    continue;
                }
                let signature = list[0];
                let sig_params = self.signature(signature).type_parameters.clone();
                let current = results.take().unwrap_or_default();
                let conflicting = !sig_params.is_empty()
                    && current.iter().any(|s| {
                        let params = self.signature(*s).type_parameters.clone();
                        !params.is_empty() && !self.compare_type_parameters_identical(&sig_params, &params)
                    });
                if conflicting {
                    break;
                }
                results = Some(current.into_iter().map(|s| self.combine_union_or_intersection_member_signatures(s, signature, true)).collect());
            }
            result = results.unwrap_or_default();
        }
        result
    }

    /// `findMatchingSignatures`.
    fn find_matching_signatures(&mut self, lists: &[Vec<SignatureId>], signature: SignatureId, list_index: usize) -> Option<Vec<SignatureId>> {
        if !self.signature(signature).type_parameters.is_empty() {
            if list_index > 0 {
                return None;
            }
            for list in &lists[1..] {
                self.find_matching_signature(list, signature, false, false, false)?;
            }
            return Some(vec![signature]);
        }
        let mut result: Vec<SignatureId> = Vec::new();
        let mut seen: Option<rustc_hash::FxHashSet<SignatureId>> = None;
        for (i, list) in lists.iter().enumerate() {
            let matched = if i == list_index {
                Some(signature)
            } else {
                self.find_matching_signature(list, signature, false, false, true).or_else(|| self.find_matching_signature(list, signature, true, false, true))
            };
            let m = matched?;
            if let Some(s) = seen.as_mut() {
                if s.insert(m) {
                    result.push(m);
                }
            } else if !result.contains(&m) {
                result.push(m);
                if result.len() > 8 {
                    seen = Some(result.iter().copied().collect());
                }
            }
        }
        Some(result)
    }

    /// `findMatchingSignature`.
    fn find_matching_signature(
        &mut self,
        list: &[SignatureId],
        signature: SignatureId,
        partial_match: bool,
        ignore_this: bool,
        ignore_return: bool,
    ) -> Option<SignatureId> {
        let relation = if partial_match { Relation::Subtype } else { Relation::Identity };
        for &s in list {
            let r = self.compare_signatures_identical(s, signature, partial_match, ignore_this, ignore_return, &mut |c: &mut Self, a, b| {
                if c.is_type_related_to(a, b, relation) { TRUE } else { FALSE }
            });
            if r != FALSE {
                return Some(s);
            }
        }
        None
    }

    /// `appendSignatures`: a signature not identical to one already there.
    fn append_signatures(&mut self, signatures: &mut Vec<SignatureId>, new: Vec<SignatureId>) {
        for sig in new {
            let fresh = signatures.is_empty()
                || signatures.clone().into_iter().all(|s| {
                    let r: Ternary = self.compare_signatures_identical(s, sig, false, false, false, &mut |c: &mut Self, a, b| {
                        if c.is_type_related_to(a, b, Relation::Identity) { TRUE } else { FALSE }
                    });
                    r == FALSE
                });
            if fresh {
                signatures.push(sig);
            }
        }
    }

    /// `appendIndexInfo`.
    fn append_index_info(&mut self, infos: &mut Vec<IndexInfo>, new: IndexInfo, union: bool) {
        for info in infos.iter_mut() {
            if info.key == new.key {
                let (value, readonly) = if union {
                    (self.get_union_type(&[info.value, new.value]), info.readonly || new.readonly)
                } else {
                    (self.get_intersection_type(&[info.value, new.value], None), info.readonly && new.readonly)
                };
                *info = IndexInfo { key: info.key, value, readonly, declaration: None };
                return;
            }
        }
        infos.push(new);
    }

    /// `findMixins`.
    fn find_mixins(&mut self, types: &[TypeId]) -> (Vec<bool>, usize) {
        let mut flags: Vec<bool> = types.iter().map(|t| self.is_mixin_constructor_type(*t)).collect();
        let mut constructor_count = 0;
        let mut mixin_count = 0;
        let mut first_mixin: Option<usize> = None;
        for (i, &t) in types.iter().enumerate() {
            if !self.get_signatures_of_type(t, true).is_empty() {
                constructor_count += 1;
            }
            if flags[i] {
                first_mixin.get_or_insert(i);
                mixin_count += 1;
            }
        }
        if constructor_count > 0
            && constructor_count == mixin_count
            && let Some(first) = first_mixin
        {
            flags[first] = false;
            mixin_count -= 1;
        }
        (flags, mixin_count)
    }

    /// `isMixinConstructorType`: `new (...args: any[]) => T`.
    fn is_mixin_constructor_type(&mut self, t: TypeId) -> bool {
        let sigs = self.get_signatures_of_type(t, true);
        if sigs.len() != 1 {
            return false;
        }
        let s = self.signature(sigs[0]).clone();
        if !s.type_parameters.is_empty() || s.parameters.len() != 1 || !s.has_rest {
            return false;
        }
        let param = self.get_type_of_symbol(s.parameters[0]);
        self.flags(param).intersects(TypeFlags::ANY) || self.array_element_type(param) == Some(self.any)
    }

    /// `includeMixinType`.
    fn include_mixin_type(&mut self, t: TypeId, types: &[TypeId], flags: &[bool], index: usize) -> TypeId {
        let mut mixed = Vec::new();
        for (i, &x) in types.iter().enumerate() {
            if i == index {
                mixed.push(t);
            } else if flags[i] {
                let sig = self.get_signatures_of_type(x, true)[0];
                mixed.push(self.return_type_of_signature(sig));
            }
        }
        self.get_intersection_type(&mixed, None)
    }

    /// `compareTypeParametersIdentical`.
    pub(crate) fn compare_type_parameters_identical(&mut self, source: &[TypeId], target: &[TypeId]) -> bool {
        if source.len() != target.len() {
            return false;
        }
        let mapper = self.mapper(Mapper::Array { sources: target.to_vec(), targets: source.to_vec() });
        for (&s, &t) in source.iter().zip(target) {
            if s == t {
                continue;
            }
            let sc = self.constraint_of_type_parameter(s).unwrap_or(self.unknown);
            let tc = self.constraint_of_type_parameter(t).unwrap_or(self.unknown);
            let tc = self.instantiate_type(tc, Some(mapper));
            if !self.is_type_related_to(sc, tc, Relation::Identity) {
                return false;
            }
        }
        true
    }

    /// `combineUnionOrIntersectionMemberSignatures`.
    pub(crate) fn combine_union_or_intersection_member_signatures(&mut self, left: SignatureId, right: SignatureId, is_union: bool) -> SignatureId {
        let l = self.signature(left).clone();
        let r = self.signature(right).clone();
        let type_parameters = if l.type_parameters.is_empty() { r.type_parameters.clone() } else { l.type_parameters.clone() };
        let param_mapper = (!l.type_parameters.is_empty() && !r.type_parameters.is_empty())
            .then(|| self.mapper(Mapper::Array { sources: r.type_parameters.clone(), targets: l.type_parameters.clone() }));
        let (parameters, has_rest) = self.combine_union_or_intersection_parameters(left, right, param_mapper, is_union);
        let this_parameter = self.combine_union_or_intersection_this_param(l.this_parameter, r.this_parameter, param_mapper, is_union);
        let mut left_signatures = match &l.composite {
            Some((true, list)) => list.clone(),
            _ => vec![left],
        };
        left_signatures.push(right);
        let mapper = match (param_mapper, &l.composite) {
            (Some(pm), Some((u, _))) if *u == is_union && l.mapper.is_some() => Some(self.mapper(Mapper::Composite(l.mapper.expect("a mapper"), pm))),
            (Some(pm), _) => Some(pm),
            (None, Some((u, _))) if *u == is_union => l.mapper,
            _ => None,
        };
        self.add_signature(Signature {
            declaration: l.declaration,
            type_parameters,
            this_parameter,
            parameters,
            min_argument_count: l.min_argument_count.max(r.min_argument_count),
            has_rest,
            composite: Some((is_union, left_signatures)),
            mapper,
            has_literal_types: l.has_literal_types || r.has_literal_types,
            ..Signature::default()
        })
    }

    /// `combineUnionOrIntersectionParameters`: each position's types
    /// intersected for a union, united for an intersection.
    fn combine_union_or_intersection_parameters(
        &mut self,
        left: SignatureId,
        right: SignatureId,
        mapper: Option<MapperId>,
        is_union: bool,
    ) -> (Vec<SymbolId>, bool) {
        let left_count = self.parameter_count(left);
        let right_count = self.parameter_count(right);
        let (longest_count, longest, shorter) = if left_count >= right_count { (left_count, left, right) } else { (right_count, right, left) };
        let either_has_rest = self.has_effective_rest_parameter(left) || self.has_effective_rest_parameter(right);
        let needs_extra_rest = either_has_rest && !self.has_effective_rest_parameter(longest);
        let mut params = Vec::with_capacity(longest_count + usize::from(needs_extra_rest));
        let longest_min = self.min_argument_count(longest);
        let shorter_min = self.min_argument_count(shorter);
        for i in 0..longest_count {
            let mut longest_type = self.try_type_at_position(longest, i).unwrap_or(self.unknown);
            if longest == right {
                longest_type = self.instantiate_type(longest_type, mapper);
            }
            let mut shorter_type = self.try_type_at_position(shorter, i).unwrap_or(self.unknown);
            if shorter == right {
                shorter_type = self.instantiate_type(shorter_type, mapper);
            }
            let combined = if is_union {
                self.get_intersection_type(&[longest_type, shorter_type], None)
            } else {
                self.get_union_type_ex(&[longest_type, shorter_type], UnionReduction::Literal, None, None)
            };
            let is_rest = either_has_rest && !needs_extra_rest && i + 1 == longest_count;
            let is_optional = i >= longest_min && i >= shorter_min;
            let left_name = (i < left_count).then(|| self.parameter_name_at_position(left, i));
            let right_name = (i < right_count).then(|| self.parameter_name_at_position(right, i));
            let name = match (left_name, right_name) {
                (Some(a), Some(b)) if a == b => a,
                (None, Some(b)) => b,
                (Some(a), None) => a,
                _ => format!("arg{i}"),
            };
            let flags = SymbolFlags::FUNCTION_SCOPED_VARIABLE
                | SymbolFlags::TRANSIENT
                | if is_optional && !is_rest { SymbolFlags::OPTIONAL } else { SymbolFlags::NONE };
            let id = self.symbols.add(Symbol::new(flags, name));
            let t = if is_rest { self.create_array_type(combined, false) } else { combined };
            self.links(id).ty = Some(t);
            params.push(id);
        }
        if needs_extra_rest {
            let id = self.symbols.add(Symbol::new(SymbolFlags::FUNCTION_SCOPED_VARIABLE | SymbolFlags::TRANSIENT, "args"));
            let element = self.type_at_position(shorter, longest_count);
            let mut t = self.create_array_type(element, false);
            if shorter == right {
                t = self.instantiate_type(t, mapper);
            }
            self.links(id).ty = Some(t);
            params.push(id);
        }
        (params, either_has_rest)
    }

    /// `combineUnionOrIntersectionThisParam`.
    fn combine_union_or_intersection_this_param(
        &mut self,
        left: Option<SymbolId>,
        right: Option<SymbolId>,
        mapper: Option<MapperId>,
        is_union: bool,
    ) -> Option<SymbolId> {
        let (Some(l), Some(r)) = (left, right) else { return left.or(right) };
        let lt = self.get_type_of_symbol(l);
        let rt = self.get_type_of_symbol(r);
        let rt = self.instantiate_type(rt, mapper);
        let t = if is_union { self.get_intersection_type(&[lt, rt], None) } else { self.get_union_type_ex(&[lt, rt], UnionReduction::Literal, None, None) };
        Some(self.create_symbol_with_type(l, t))
    }

    /// `getParameterNameAtPosition`.
    fn parameter_name_at_position(&mut self, s: SignatureId, pos: usize) -> String {
        let sig = self.signature(s).clone();
        let param_count = sig.parameters.len() - usize::from(sig.has_rest);
        if pos < param_count {
            return self.symbols.get(sig.parameters[pos]).name.clone();
        }
        match sig.parameters.last() {
            Some(rest) if sig.has_rest => {
                let rest_name = self.symbols.get(*rest).name.clone();
                format!("{rest_name}_{}", pos - param_count)
            }
            _ => format!("arg{pos}"),
        }
    }
}
