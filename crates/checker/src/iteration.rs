//! The iteration protocol as `tsc` reads it: what a `for..of`, a spread,
//! an array pattern or a `yield*` gets out of a value, from its
//! `[Symbol.iterator]()` and that iterator's `next`, `return` and `throw`,
//! and what a generator function's body makes of its `yield`s. Ported from
//! `getIterationTypesOfIterable` and its neighbours in `checker.go`.

use crate::checker::Checker;
use crate::facts::TypeFacts;
use crate::types::*;

pub(crate) mod usage {
    pub const ALLOWS_SYNC_ITERABLES: u32 = 1 << 0;
    pub const ALLOWS_ASYNC_ITERABLES: u32 = 1 << 1;
    pub const ALLOWS_STRING_INPUT: u32 = 1 << 2;
    pub const FOR_OF_FLAG: u32 = 1 << 3;
    pub const POSSIBLY_OUT_OF_BOUNDS: u32 = 1 << 7;
    pub const SPREAD: u32 = ALLOWS_SYNC_ITERABLES | (1 << 5);
    pub const DESTRUCTURING: u32 = ALLOWS_SYNC_ITERABLES | (1 << 6);
    pub const FOR_OF: u32 = ALLOWS_SYNC_ITERABLES | ALLOWS_STRING_INPUT | FOR_OF_FLAG;
    pub const FOR_AWAIT_OF: u32 = ALLOWS_SYNC_ITERABLES | ALLOWS_ASYNC_ITERABLES | ALLOWS_STRING_INPUT | FOR_OF_FLAG;
    pub const YIELD_STAR: u32 = ALLOWS_SYNC_ITERABLES | (1 << 4);
    pub const ASYNC_YIELD_STAR: u32 = ALLOWS_SYNC_ITERABLES | ALLOWS_ASYNC_ITERABLES | (1 << 4);
    pub const GENERATOR_RETURN_TYPE: u32 = ALLOWS_SYNC_ITERABLES;
    pub const ASYNC_GENERATOR_RETURN_TYPE: u32 = ALLOWS_ASYNC_ITERABLES;
    pub const CACHE_FLAGS: u32 = ALLOWS_SYNC_ITERABLES | ALLOWS_ASYNC_ITERABLES | FOR_OF_FLAG;
}

/// `IterationTypes`: what an iterator yields, returns and is sent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct IterationTypes {
    pub(crate) yield_type: Option<TypeId>,
    pub(crate) return_type: Option<TypeId>,
    pub(crate) next_type: Option<TypeId>,
}

impl IterationTypes {
    fn all(t: TypeId) -> Self {
        IterationTypes { yield_type: Some(t), return_type: Some(t), next_type: Some(t) }
    }

    pub(crate) fn has_types(&self) -> bool {
        self.yield_type.is_some() || self.return_type.is_some() || self.next_type.is_some()
    }

    pub(crate) fn get(&self, kind: IterationTypeKind) -> Option<TypeId> {
        match kind {
            IterationTypeKind::Yield => self.yield_type,
            IterationTypeKind::Return => self.return_type,
            IterationTypeKind::Next => self.next_type,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IterationTypeKind {
    Yield,
    Return,
    Next,
}

/// The global types the sync and the async halves of the protocol are
/// read through (`IterationTypesResolver`).
struct Resolver {
    is_async: bool,
    iterator_symbol_name: &'static str,
    iterable: &'static str,
    iterator_object: &'static str,
    iterable_iterator: &'static str,
    generator: &'static str,
    iterator: &'static str,
    builtin_iterators: &'static [&'static str],
}

const SYNC: Resolver = Resolver {
    is_async: false,
    iterator_symbol_name: "iterator",
    iterable: "Iterable",
    iterator_object: "IteratorObject",
    iterable_iterator: "IterableIterator",
    generator: "Generator",
    iterator: "Iterator",
    builtin_iterators: &["ArrayIterator", "MapIterator", "SetIterator", "StringIterator"],
};

const ASYNC: Resolver = Resolver {
    is_async: true,
    iterator_symbol_name: "asyncIterator",
    iterable: "AsyncIterable",
    iterator_object: "AsyncIteratorObject",
    iterable_iterator: "AsyncIterableIterator",
    generator: "AsyncGenerator",
    iterator: "AsyncIterator",
    builtin_iterators: &["ReadableStreamAsyncIterator"],
};

impl<'a> Checker<'a> {
    /// A global generic type by name, nothing where the lib lacks it or
    /// declares it with another number of type parameters
    /// (`getGlobalType`'s `emptyGenericType`).
    fn global_generic_type(&mut self, name: &str) -> Option<TypeId> {
        let arity = match name {
            "ArrayIterator"
            | "MapIterator"
            | "SetIterator"
            | "StringIterator"
            | "ReadableStreamAsyncIterator"
            | "IteratorYieldResult"
            | "IteratorReturnResult" => 1,
            _ => 3,
        };
        let s = self.global_symbol(name)?;
        if !self.symbols.get(s).flags.intersects(crate::symbol::SymbolFlags::CLASS | crate::symbol::SymbolFlags::INTERFACE) {
            return None;
        }
        let t = self.get_declared_type_of_symbol(s);
        (self.interface_type_parameters(t).len() == arity).then_some(t)
    }

    pub(crate) fn is_reference_to_global(&mut self, t: TypeId, name: &str) -> bool {
        let TypeData::Object(ObjectKind::Reference { target, .. }) = self.ty(t).data else { return false };
        self.global_generic_type(name) == Some(target)
    }

    /// `createTypeFromGenericGlobalType`.
    fn create_global_reference(&mut self, name: &str, args: Vec<TypeId>) -> Option<TypeId> {
        let target = self.global_generic_type(name)?;
        Some(self.create_type_reference(target, args))
    }

    /// `createIterableType`.
    pub(crate) fn create_iterable_type(&mut self, iterated: TypeId) -> Option<TypeId> {
        self.create_global_reference("Iterable", vec![iterated, self.void, self.undefined])
    }

    /// `resolveIterationType`: the awaited type for the async protocol.
    fn resolve_iteration_type(&mut self, r: &Resolver, t: TypeId) -> Option<TypeId> {
        if !r.is_async {
            return Some(t);
        }
        let awaited = self.get_awaited_type(t);
        (awaited != self.error || t == self.error).then_some(awaited)
    }

    fn resolved_iteration_types(&mut self, r: &Resolver, yield_type: TypeId, return_type: TypeId, next_type: TypeId) -> IterationTypes {
        IterationTypes {
            yield_type: Some(self.resolve_iteration_type(r, yield_type).unwrap_or(yield_type)),
            return_type: Some(self.resolve_iteration_type(r, return_type).unwrap_or(return_type)),
            next_type: Some(next_type),
        }
    }

    /// `getBuiltinIteratorReturnType`, under `strictBuiltinIteratorReturn`.
    fn builtin_iterator_return_type(&self) -> TypeId {
        self.undefined
    }

    /// `checkIteratedTypeOrElementType`.
    pub(crate) fn check_iterated_type_or_element_type(&mut self, usage: u32, t: TypeId) -> TypeId {
        if self.flags(t).intersects(TypeFlags::ANY) {
            return t;
        }
        self.get_iterated_type_or_element_type(usage, t).unwrap_or(self.any)
    }

    /// `getIteratedTypeOrElementType`.
    pub(crate) fn get_iterated_type_or_element_type(&mut self, usage: u32, input: TypeId) -> Option<TypeId> {
        let allow_async = usage & usage::ALLOWS_ASYNC_ITERABLES != 0;
        if input == self.never {
            return None;
        }
        let iterable_exists = self.global_generic_type("Iterable").is_some();
        let possibly_out_of_bounds = self.options.no_unchecked_indexed_access && usage & usage::POSSIBLY_OUT_OF_BOUNDS != 0;
        if iterable_exists || allow_async {
            let types = self.get_iteration_types_of_iterable(input, usage);
            if types.yield_type.is_some() || iterable_exists {
                let y = types.yield_type?;
                return Some(if possibly_out_of_bounds { self.include_undefined_in_index_signature(y) } else { y });
            }
        }
        let mut array_type = input;
        let mut has_string_constituent = false;
        if usage & usage::ALLOWS_STRING_INPUT != 0 {
            if self.flags(array_type).intersects(TypeFlags::UNION) {
                let members = self.ty(input).types().to_vec();
                let filtered: Vec<TypeId> = members.iter().copied().filter(|m| !self.flags(*m).intersects(TypeFlags::STRING_LIKE)).collect();
                if filtered.len() != members.len() {
                    array_type = self.get_union_type_ex(&filtered, crate::checker::UnionReduction::Subtype, None, None);
                }
            } else if self.flags(array_type).intersects(TypeFlags::STRING_LIKE) {
                array_type = self.never;
            }
            has_string_constituent = array_type != input;
            if has_string_constituent && self.flags(array_type).intersects(TypeFlags::NEVER) {
                return Some(if possibly_out_of_bounds { self.include_undefined_in_index_signature(self.string) } else { self.string });
            }
        }
        if !self.is_array_like_type(array_type) {
            if has_string_constituent {
                return Some(if possibly_out_of_bounds { self.include_undefined_in_index_signature(self.string) } else { self.string });
            }
            return None;
        }
        let element = self.get_index_info_of_type(array_type, self.number).map(|i| i.value);
        if has_string_constituent && let Some(e) = element {
            if self.flags(e).intersects(TypeFlags::STRING_LIKE) && !self.options.no_unchecked_indexed_access {
                return Some(self.string);
            }
            let mut types = vec![e, self.string];
            if possibly_out_of_bounds {
                types.push(self.undefined);
            }
            return Some(self.get_union_type_ex(&types, crate::checker::UnionReduction::Subtype, None, None));
        }
        let element = element?;
        if usage & usage::POSSIBLY_OUT_OF_BOUNDS != 0 {
            return Some(self.include_undefined_in_index_signature(element));
        }
        Some(element)
    }

    /// `includeUndefinedInIndexSignature`.
    pub(crate) fn include_undefined_in_index_signature(&mut self, t: TypeId) -> TypeId {
        if !self.options.no_unchecked_indexed_access {
            return t;
        }
        self.get_union_type(&[t, self.undefined])
    }

    /// `getIterationTypeOfIterable`.
    pub(crate) fn get_iteration_type_of_iterable(&mut self, usage: u32, kind: IterationTypeKind, input: TypeId) -> Option<TypeId> {
        if self.flags(input).intersects(TypeFlags::ANY) {
            return None;
        }
        self.get_iteration_types_of_iterable(input, usage).get(kind)
    }

    /// `getIterationTypesOfIterable`.
    pub(crate) fn get_iteration_types_of_iterable(&mut self, t: TypeId, usage: u32) -> IterationTypes {
        let t = self.get_reduced_type(t);
        if self.flags(t).intersects(TypeFlags::ANY) {
            return IterationTypes::all(self.any);
        }
        let key = (t, usage & usage::CACHE_FLAGS);
        if let Some(cached) = self.iteration_types_cache.get(&key) {
            return *cached;
        }
        let result = self.get_iteration_types_of_iterable_worker(t, usage);
        self.iteration_types_cache.insert(key, result);
        result
    }

    fn get_iteration_types_of_iterable_worker(&mut self, t: TypeId, usage: u32) -> IterationTypes {
        if self.flags(t).intersects(TypeFlags::UNION) {
            let members = self.ty(t).types().to_vec();
            let mut all = Vec::with_capacity(members.len());
            for m in members {
                let types = self.get_iteration_types_of_iterable_worker(m, usage);
                if !types.has_types() {
                    return IterationTypes::default();
                }
                all.push(types);
            }
            return self.combine_iteration_types(&all);
        }
        if usage & usage::ALLOWS_ASYNC_ITERABLES != 0 {
            let types = self.get_iteration_types_of_iterable_fast(t, &ASYNC);
            if types.has_types() {
                return if usage & usage::FOR_OF_FLAG != 0 { self.get_async_from_sync_iteration_types(types) } else { types };
            }
            let types = self.get_iteration_types_of_iterable_slow(t, &ASYNC);
            if types.has_types() {
                return types;
            }
        }
        if usage & usage::ALLOWS_SYNC_ITERABLES != 0 {
            let mut types = self.get_iteration_types_of_iterable_fast(t, &SYNC);
            if !types.has_types() {
                types = self.get_iteration_types_of_iterable_slow(t, &SYNC);
            }
            if types.has_types() {
                return if usage & usage::ALLOWS_ASYNC_ITERABLES != 0 { self.get_async_from_sync_iteration_types(types) } else { types };
            }
        }
        IterationTypes::default()
    }

    fn get_iteration_types_of_iterable_fast(&mut self, t: TypeId, r: &Resolver) -> IterationTypes {
        if self.is_reference_to_global(t, r.iterable)
            || self.is_reference_to_global(t, r.iterator_object)
            || self.is_reference_to_global(t, r.iterable_iterator)
            || self.is_reference_to_global(t, r.generator)
        {
            let args = self.type_arguments(t);
            return self.resolved_iteration_types(r, args[0], args[1], args[2]);
        }
        self.builtin_iterator_types(t, r)
    }

    /// The `ArrayIterator<T>` family, which yields its argument and
    /// returns the builtin iterator return type.
    fn builtin_iterator_types(&mut self, t: TypeId, r: &Resolver) -> IterationTypes {
        for name in r.builtin_iterators {
            if self.is_reference_to_global(t, name) {
                let y = self.type_arguments(t)[0];
                let ret = self.builtin_iterator_return_type();
                return self.resolved_iteration_types(r, y, ret, self.unknown);
            }
        }
        IterationTypes::default()
    }

    fn combine_iteration_types(&mut self, all: &[IterationTypes]) -> IterationTypes {
        let union_of = |c: &mut Self, f: fn(&IterationTypes) -> Option<TypeId>| {
            let types: Vec<TypeId> = all.iter().filter_map(f).collect();
            (!types.is_empty()).then(|| c.get_union_type(&types))
        };
        IterationTypes {
            yield_type: union_of(self, |t| t.yield_type),
            return_type: union_of(self, |t| t.return_type),
            next_type: union_of(self, |t| t.next_type),
        }
    }

    /// `getAsyncFromSyncIterationTypes`.
    fn get_async_from_sync_iteration_types(&mut self, types: IterationTypes) -> IterationTypes {
        if !types.has_types() || (types.yield_type == Some(self.any) && types.return_type == Some(self.any) && types.next_type == Some(self.any)) {
            return types;
        }
        let awaited = |c: &mut Self, t: Option<TypeId>| t.map(|t| c.get_awaited_type(t)).filter(|a| *a != c.error).unwrap_or(c.any);
        IterationTypes { yield_type: Some(awaited(self, types.yield_type)), return_type: Some(awaited(self, types.return_type)), next_type: types.next_type }
    }

    /// Which of `Symbol`'s own well-known symbols a property name is the key
    /// of, as `getPropertyNameForKnownSymbolName` spells one: `iterator` for
    /// the name `[Symbol.iterator]` is declared under.
    pub fn known_symbol_of_property(&mut self, property: &str) -> Option<&'static str> {
        const KNOWN: &[&str] = &[
            "iterator", "asyncIterator", "dispose", "asyncDispose", "hasInstance", "isConcatSpreadable",
            "match", "matchAll", "replace", "search", "species", "split", "toPrimitive", "toStringTag",
            "unscopables", "metadata",
        ];
        if !property.starts_with("__@") {
            return None;
        }
        KNOWN.iter().copied().find(|k| self.property_name_for_known_symbol_name(k) == property)
    }

    /// `getPropertyNameForKnownSymbolName`.
    pub(crate) fn property_name_for_known_symbol_name(&mut self, name: &str) -> String {
        if let Some(ctor) = self.global_symbol("Symbol") {
            let ctor_type = self.get_type_of_symbol(ctor);
            if let Some(unique) = self.get_type_of_property_of_type(ctor_type, name)
                && let Some(n) = self.property_name_of_type(unique)
            {
                return n;
            }
        }
        format!("__@{name}")
    }

    fn get_iteration_types_of_iterable_slow(&mut self, t: TypeId, r: &Resolver) -> IterationTypes {
        let name = self.property_name_for_known_symbol_name(r.iterator_symbol_name);
        let Some(method) = self.get_property_of_type(t, &name) else { return IterationTypes::default() };
        if self.symbols.get(method).flags.intersects(crate::symbol::SymbolFlags::OPTIONAL) {
            return IterationTypes::default();
        }
        let method_type = self.get_type_of_symbol(method);
        if self.flags(method_type).intersects(TypeFlags::ANY) {
            return IterationTypes::all(self.any);
        }
        let signatures = self.get_signatures_of_type(method_type, false);
        let mut returns = Vec::new();
        for s in signatures {
            if self.min_argument_count(s) == 0 {
                returns.push(self.return_type_of_signature(s));
            }
        }
        if returns.is_empty() {
            return IterationTypes::default();
        }
        let iterator = self.get_intersection_type(&returns, None);
        self.get_iteration_types_of_iterator(iterator, r)
    }

    /// `getIterationTypesOfIterator`.
    fn get_iteration_types_of_iterator(&mut self, t: TypeId, r: &Resolver) -> IterationTypes {
        if self.flags(t).intersects(TypeFlags::ANY) {
            return IterationTypes::all(self.any);
        }
        let fast = self.get_iteration_types_of_iterator_fast(t, r);
        if fast.has_types() {
            return fast;
        }
        let next = self.get_iteration_types_of_method(t, r, "next");
        let ret = self.get_iteration_types_of_method(t, r, "return");
        let throw = self.get_iteration_types_of_method(t, r, "throw");
        self.combine_iteration_types(&[next, ret, throw])
    }

    fn get_iteration_types_of_iterator_fast(&mut self, t: TypeId, r: &Resolver) -> IterationTypes {
        if self.is_reference_to_global(t, r.iterator)
            || self.is_reference_to_global(t, r.iterator_object)
            || self.is_reference_to_global(t, r.iterable_iterator)
            || self.is_reference_to_global(t, r.generator)
        {
            let args = self.type_arguments(t);
            return self.resolved_iteration_types(r, args[0], args[1], args[2]);
        }
        self.builtin_iterator_types(t, r)
    }

    /// `getIterationTypesOfMethod`.
    fn get_iteration_types_of_method(&mut self, t: TypeId, r: &Resolver, method_name: &str) -> IterationTypes {
        let method = self.get_property_of_type(t, method_name);
        if method.is_none() && method_name != "next" {
            return IterationTypes::default();
        }
        let method_type = match method {
            Some(m) if !(method_name == "next" && self.symbols.get(m).flags.intersects(crate::symbol::SymbolFlags::OPTIONAL)) => {
                let mt = self.get_type_of_symbol(m);
                Some(if method_name == "next" { mt } else { self.get_type_with_facts(mt, TypeFacts::NE_UNDEFINED_OR_NULL) })
            }
            _ => None,
        };
        if let Some(mt) = method_type
            && self.flags(mt).intersects(TypeFlags::ANY)
        {
            return IterationTypes::all(self.any);
        }
        let signatures = match method_type {
            Some(mt) => self.get_signatures_of_type(mt, false),
            None => Vec::new(),
        };
        if signatures.is_empty() {
            return IterationTypes::default();
        }
        // A method that comes only from the global iterator or generator
        // reads its iteration types off the type arguments, as the fast
        // path would, so `undefined` stays out of next and return.
        if signatures.len() == 1
            && let Some(mt) = method_type
            && let Some(mt_symbol) = self.ty(mt).symbol
        {
            let generator = self.global_generic_type(r.generator);
            let iterator = self.global_generic_type(r.iterator);
            let member_of = |c: &Self, g: Option<TypeId>| {
                g.and_then(|g| c.ty(g).symbol).and_then(|s| c.symbols.get(s).members.as_ref().and_then(|m| m.get(method_name)).copied()) == Some(mt_symbol)
            };
            let owner = if member_of(self, generator) {
                generator
            } else if member_of(self, iterator) {
                iterator
            } else {
                None
            };
            if let Some(owner) = owner
                && let Some(mapper) = self.anonymous_type_mapper(mt)
            {
                let params = self.type_parameters_of_declared(owner);
                if params.len() >= 3 {
                    let y = self.instantiate_type(params[0], Some(mapper));
                    let ret = self.instantiate_type(params[1], Some(mapper));
                    let next = (method_name == "next").then(|| self.instantiate_type(params[2], Some(mapper)));
                    return IterationTypes { yield_type: Some(y), return_type: Some(ret), next_type: next };
                }
            }
        }
        let mut parameter_types = Vec::new();
        let mut return_types = Vec::new();
        for s in &signatures {
            if method_name != "throw" && !self.signature(*s).parameters.is_empty() {
                parameter_types.push(self.type_at_position(*s, 0));
            }
            return_types.push(self.return_type_of_signature(*s));
        }
        let mut returns = Vec::new();
        let mut next_type = None;
        if method_name != "throw" {
            let parameter_type = if parameter_types.is_empty() { self.unknown } else { self.get_union_type(&parameter_types) };
            if method_name == "next" {
                next_type = Some(parameter_type);
            } else if method_name == "return" {
                let resolved = self.resolve_iteration_type(r, parameter_type).unwrap_or(self.any);
                returns.push(resolved);
            }
        }
        let method_return = if return_types.is_empty() { self.never } else { self.get_intersection_type(&return_types, None) };
        let resolved = self.resolve_iteration_type(r, method_return).unwrap_or(self.any);
        let result = self.get_iteration_types_of_iterator_result(resolved);
        let yield_type = if result.has_types() {
            returns.push(result.return_type.unwrap_or(self.any));
            result.yield_type.unwrap_or(self.any)
        } else {
            returns.push(self.any);
            self.any
        };
        let return_type = self.get_union_type(&returns);
        IterationTypes { yield_type: Some(yield_type), return_type: Some(return_type), next_type }
    }

    /// The mapper an instantiated anonymous type carries.
    fn anonymous_type_mapper(&self, t: TypeId) -> Option<crate::mapper::MapperId> {
        match &self.ty(t).data {
            TypeData::Object(ObjectKind::Anonymous { mapper, .. }) => *mapper,
            _ => None,
        }
    }

    /// The type parameters a generic interface declares.
    fn type_parameters_of_declared(&mut self, t: TypeId) -> Vec<TypeId> {
        match &self.ty(t).data {
            TypeData::Object(ObjectKind::Interface { type_parameters, .. }) => type_parameters.clone(),
            _ => Vec::new(),
        }
    }

    /// `getIterationTypesOfIteratorResult`.
    fn get_iteration_types_of_iterator_result(&mut self, t: TypeId) -> IterationTypes {
        if self.flags(t).intersects(TypeFlags::ANY) {
            return IterationTypes::all(self.any);
        }
        if self.is_reference_to_global(t, "IteratorYieldResult") {
            return IterationTypes { yield_type: Some(self.type_arguments(t)[0]), ..IterationTypes::default() };
        }
        if self.is_reference_to_global(t, "IteratorReturnResult") {
            return IterationTypes { return_type: Some(self.type_arguments(t)[0]), ..IterationTypes::default() };
        }
        let yield_result = self.filter_type(t, |c, x| c.is_iterator_result(x, IterationTypeKind::Yield));
        let yield_type = if yield_result != self.never { self.get_type_of_property_of_type(yield_result, "value") } else { None };
        let return_result = self.filter_type(t, |c, x| c.is_iterator_result(x, IterationTypeKind::Return));
        let return_type = if return_result != self.never { self.get_type_of_property_of_type(return_result, "value") } else { None };
        if yield_type.is_none() && return_type.is_none() {
            return IterationTypes::default();
        }
        IterationTypes { yield_type, return_type: Some(return_type.unwrap_or(self.void)), next_type: None }
    }

    /// `isIteratorResult`.
    fn is_iterator_result(&mut self, t: TypeId, kind: IterationTypeKind) -> bool {
        let done = self.get_type_of_property_of_type(t, "done").unwrap_or(self.false_);
        let source = if kind == IterationTypeKind::Yield { self.false_ } else { self.true_ };
        self.is_type_assignable_to(source, done)
    }

    // ------------------------------------------------------- generators

    /// `getIterationTypesOfGeneratorFunctionReturnType`.
    pub(crate) fn get_iteration_types_of_generator_function_return_type(&mut self, t: TypeId, is_async: bool) -> IterationTypes {
        if self.flags(t).intersects(TypeFlags::ANY) {
            return IterationTypes::all(self.any);
        }
        let usage = if is_async { usage::ASYNC_GENERATOR_RETURN_TYPE } else { usage::GENERATOR_RETURN_TYPE };
        let result = self.get_iteration_types_of_iterable(t, usage);
        if result.has_types() {
            return result;
        }
        self.get_iteration_types_of_iterator(t, if is_async { &ASYNC } else { &SYNC })
    }

    /// `getIterationTypeOfGeneratorFunctionReturnType`.
    pub(crate) fn get_iteration_type_of_generator_function_return_type(&mut self, kind: IterationTypeKind, t: TypeId, is_async: bool) -> Option<TypeId> {
        if self.flags(t).intersects(TypeFlags::ANY) {
            return None;
        }
        self.get_iteration_types_of_generator_function_return_type(t, is_async).get(kind)
    }

    /// `createGeneratorType`.
    pub(crate) fn create_generator_type(&mut self, yield_type: TypeId, return_type: TypeId, next_type: TypeId, is_async: bool) -> TypeId {
        let r = if is_async { &ASYNC } else { &SYNC };
        let y = self.resolve_iteration_type(r, yield_type).unwrap_or(self.unknown);
        let ret = self.resolve_iteration_type(r, return_type).unwrap_or(self.unknown);
        if self.global_generic_type(r.generator).is_none() {
            return match self.global_generic_type(r.iterable_iterator) {
                Some(_) => self.create_global_reference(r.iterable_iterator, vec![y, ret, next_type]).unwrap_or(self.empty_object),
                None => self.empty_object,
            };
        }
        self.create_global_reference(r.generator, vec![y, ret, next_type]).unwrap_or(self.empty_object)
    }

    /// `checkGeneratorInstantiationAssignabilityToReturnType`.
    pub(crate) fn generator_instantiation_assignable_to_return_type(&mut self, t: TypeId, is_async: bool) -> bool {
        let y = self.get_iteration_type_of_generator_function_return_type(IterationTypeKind::Yield, t, is_async).unwrap_or(self.any);
        let ret = self.get_iteration_type_of_generator_function_return_type(IterationTypeKind::Return, t, is_async).unwrap_or(y);
        let next = self.get_iteration_type_of_generator_function_return_type(IterationTypeKind::Next, t, is_async).unwrap_or(self.unknown);
        let instantiation = self.create_generator_type(y, ret, next, is_async);
        self.is_type_assignable_to(instantiation, t)
    }

    /// `getYieldedTypeOfYieldExpression`.
    pub(crate) fn yielded_type_of_yield_expression(&mut self, is_star: bool, expression_type: TypeId, is_async: bool) -> TypeId {
        let yielded = if is_star {
            self.check_iterated_type_or_element_type(if is_async { usage::ASYNC_YIELD_STAR } else { usage::YIELD_STAR }, expression_type)
        } else {
            expression_type
        };
        if !is_async {
            return yielded;
        }
        let awaited = self.get_awaited_type(yielded);
        if awaited == self.error && yielded != self.error { self.any } else { awaited }
    }
}
