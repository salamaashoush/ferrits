//! `getAwaitedType` and `getPromisedTypeOfPromise`: what `await` and an
//! async function's `return` make of a type, a promise being anything with
//! a `then` whose first callback's first parameter is the value, and a
//! generic type wrapped in `Awaited<T>` where it may itself be a promise.

use rustc_hash::FxHashMap;

use crate::checker::Checker;
use crate::facts::TypeFacts;
use crate::types::*;

/// What the two caches keyed by type hold (`CachedTypeKindPromisedTypeOfPromise`
/// and `CachedTypeKindAwaitedType`).
#[derive(Default)]
pub(crate) struct AwaitedCaches {
    promised: FxHashMap<TypeId, TypeId>,
    awaited: FxHashMap<TypeId, TypeId>,
    /// `awaitedTypeStack`: the promises being unwrapped, which a promise
    /// promising itself would loop through.
    stack: Vec<TypeId>,
}

impl Checker<'_> {
    /// `getPromisedTypeOfPromise`.
    pub(crate) fn get_promised_type_of_promise(&mut self, t: TypeId) -> Option<TypeId> {
        if self.flags(t).intersects(TypeFlags::ANY) {
            return None;
        }
        if let Some(r) = self.awaited_caches.promised.get(&t) {
            return Some(*r);
        }
        if let TypeData::Object(ObjectKind::Reference { target, args }) = &self.ty(t).data
            && self.ty(*target).symbol.is_some()
            && self.ty(*target).symbol == self.global_symbol("Promise")
            && !args.is_empty()
        {
            let r = args[0];
            self.awaited_caches.promised.insert(t, r);
            return Some(r);
        }
        let base = self.base_constraint_or_type(t);
        if self.all_types_assignable_to_kind(base, TypeFlags::PRIMITIVE | TypeFlags::NEVER) {
            return None;
        }
        let then = self.get_type_of_property_of_type(t, "then")?;
        if self.flags(then).intersects(TypeFlags::ANY) {
            return None;
        }
        let then_signatures = self.get_signatures_of_type(then, false);
        if then_signatures.is_empty() {
            return None;
        }
        let mut candidates = Vec::new();
        for s in then_signatures {
            match self.this_type_of_signature(s) {
                Some(this) if this != self.void && !self.is_type_subtype_of(t, this) => {}
                _ => candidates.push(s),
            }
        }
        if candidates.is_empty() {
            return None;
        }
        let firsts: Vec<TypeId> = candidates.iter().map(|s| self.type_of_first_parameter_of_signature(*s)).collect();
        let union = self.get_union_type(&firsts);
        let onfulfilled = self.get_type_with_facts(union, TypeFacts::NE_UNDEFINED_OR_NULL);
        if self.flags(onfulfilled).intersects(TypeFlags::ANY) {
            return None;
        }
        let onfulfilled_signatures = self.get_signatures_of_type(onfulfilled, false);
        if onfulfilled_signatures.is_empty() {
            return None;
        }
        let values: Vec<TypeId> = onfulfilled_signatures.iter().map(|s| self.type_of_first_parameter_of_signature(*s)).collect();
        let r = self.get_union_type_ex(&values, crate::checker::UnionReduction::Subtype, None, None);
        self.awaited_caches.promised.insert(t, r);
        Some(r)
    }

    /// `getTypeOfFirstParameterOfSignature`.
    fn type_of_first_parameter_of_signature(&mut self, s: SignatureId) -> TypeId {
        if self.signature(s).parameters.is_empty() { self.never } else { self.type_at_position(s, 0) }
    }

    /// `allTypesAssignableToKind`.
    pub(crate) fn all_types_assignable_to_kind(&mut self, t: TypeId, kind: TypeFlags) -> bool {
        if self.flags(t).intersects(TypeFlags::UNION) {
            return self.ty(t).types().to_vec().into_iter().all(|m| self.all_types_assignable_to_kind(m, kind));
        }
        self.is_type_assignable_to_kind(t, kind, false)
    }

    /// `getAwaitedTypeNoAlias`: nothing where a promise promises itself or
    /// a value has a `then` that is not a promise's.
    pub(crate) fn get_awaited_type_no_alias(&mut self, t: TypeId) -> Option<TypeId> {
        if self.flags(t).intersects(TypeFlags::ANY) || self.is_awaited_type_instantiation(t) {
            return Some(t);
        }
        if let Some(r) = self.awaited_caches.awaited.get(&t) {
            return Some(*r);
        }
        if self.flags(t).intersects(TypeFlags::UNION) {
            if self.awaited_caches.stack.contains(&t) {
                return None;
            }
            self.awaited_caches.stack.push(t);
            let mapped = self.map_type_opt(t, &mut |c, m| c.get_awaited_type_no_alias(m), false);
            self.awaited_caches.stack.pop();
            let mapped = mapped?;
            self.awaited_caches.awaited.insert(t, mapped);
            return Some(mapped);
        }
        if self.is_awaited_type_needed(t) {
            self.awaited_caches.awaited.insert(t, t);
            return Some(t);
        }
        if let Some(promised) = self.get_promised_type_of_promise(t) {
            if promised == t || self.awaited_caches.stack.contains(&promised) {
                return None;
            }
            self.awaited_caches.stack.push(t);
            let awaited = self.get_awaited_type_no_alias(promised);
            self.awaited_caches.stack.pop();
            let awaited = awaited?;
            self.awaited_caches.awaited.insert(t, awaited);
            return Some(awaited);
        }
        if self.is_thenable_type(t) {
            return None;
        }
        self.awaited_caches.awaited.insert(t, t);
        Some(t)
    }

    /// `getAwaitedType`, `errorType` where nothing can be awaited
    /// (`checkAwaitedType`).
    pub fn get_awaited_type(&mut self, t: TypeId) -> TypeId {
        match self.get_awaited_type_no_alias(t) {
            Some(a) => self.create_awaited_type_if_needed(a),
            None => self.error,
        }
    }

    /// `checkAwaitedType` without the alias, `errorType` where nothing can
    /// be awaited.
    pub(crate) fn awaited_type_no_alias_or_error(&mut self, t: TypeId) -> TypeId {
        self.get_awaited_type_no_alias(t).unwrap_or(self.error)
    }

    /// `isThenableType`.
    fn is_thenable_type(&mut self, t: TypeId) -> bool {
        let base = self.base_constraint_or_type(t);
        if self.all_types_assignable_to_kind(base, TypeFlags::PRIMITIVE | TypeFlags::NEVER) {
            return false;
        }
        let Some(then) = self.get_type_of_property_of_type(t, "then") else { return false };
        let present = self.get_type_with_facts(then, TypeFacts::NE_UNDEFINED_OR_NULL);
        !self.get_signatures_of_type(present, false).is_empty()
    }

    /// `isAwaitedTypeNeeded`: a generic type that might be a promise.
    fn is_awaited_type_needed(&mut self, t: TypeId) -> bool {
        if self.flags(t).intersects(TypeFlags::ANY) || self.is_awaited_type_instantiation(t) {
            return false;
        }
        if !self.is_generic_object_type(t) {
            return false;
        }
        match self.base_constraint_of_type(t) {
            Some(c) => self.flags(c).intersects(TypeFlags::ANY_OR_UNKNOWN) || self.is_empty_object_type(c) || self.some_type(c, |c, x| c.is_thenable_type(x)),
            None => self.maybe_type_of_kind(t, TypeFlags::TYPE_VARIABLE),
        }
    }

    /// `createAwaitedTypeIfNeeded`.
    fn create_awaited_type_if_needed(&mut self, t: TypeId) -> TypeId {
        if self.is_awaited_type_needed(t)
            && let Some(awaited) = self.global_symbol("Awaited")
        {
            let unwrapped = self.unwrap_awaited_type(t);
            return self.get_type_alias_instantiation(awaited, vec![unwrapped]);
        }
        t
    }

    /// `unwrapAwaitedType`.
    pub(crate) fn unwrap_awaited_type(&mut self, t: TypeId) -> TypeId {
        if self.flags(t).intersects(TypeFlags::UNION) {
            return self.map_type(t, |c, x| c.unwrap_awaited_type(x));
        }
        if self.is_awaited_type_instantiation(t) {
            return self.ty(t).alias.as_ref().map_or(t, |a| a.args[0]);
        }
        t
    }

    /// `isAwaitedTypeInstantiation`.
    fn is_awaited_type_instantiation(&self, t: TypeId) -> bool {
        if !self.flags(t).intersects(TypeFlags::CONDITIONAL) {
            return false;
        }
        let Some(awaited) = self.global_symbol("Awaited") else { return false };
        self.ty(t).alias.as_ref().is_some_and(|a| a.symbol == awaited && a.args.len() == 1)
    }
}
