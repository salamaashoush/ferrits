//! `getWidenedType`: an object or array literal's type as a declaration
//! holds it, fresh literals made regular and, across the object literals of
//! one union, a property one of them lacks added to it as optional
//! `undefined`.

use std::rc::Rc;
use rustc_hash::FxHashMap;

use crate::checker::{Checker, UnionReduction};
use crate::symbol::{Symbol, SymbolFlags, SymbolId};
use crate::types::*;

/// `WideningContext`, held in an arena and named by index.
#[derive(Default)]
struct Context {
    parent: Option<usize>,
    property_name: String,
    siblings: Option<Vec<TypeId>>,
    resolved_properties: Option<Vec<SymbolId>>,
    children: FxHashMap<String, usize>,
    widened: FxHashMap<TypeId, TypeId>,
}

#[derive(Default)]
pub(crate) struct WideningCaches {
    widened: FxHashMap<TypeId, TypeId>,
    undefined_properties: FxHashMap<String, SymbolId>,
    array_literals: FxHashMap<TypeId, TypeId>,
}

impl Checker<'_> {
    /// `createArrayLiteralType`: a copy of the reference marked as written
    /// as a literal, which is what makes it widen.
    pub(crate) fn create_array_literal_type(&mut self, t: TypeId) -> TypeId {
        if !matches!(self.ty(t).data, TypeData::Object(ObjectKind::Reference { .. })) {
            return t;
        }
        if let Some(l) = self.widening.array_literals.get(&t) {
            return *l;
        }
        let mut copy = self.ty(t).clone();
        copy.object_flags |= ObjectFlags::ARRAY_LITERAL | ObjectFlags::CONTAINS_OBJECT_OR_ARRAY_LITERAL;
        let id = self.add(copy);
        self.widening.array_literals.insert(t, id);
        id
    }

    /// `getWidenedType`.
    pub(crate) fn get_widened_type(&mut self, t: TypeId) -> TypeId {
        let mut arena = Vec::new();
        self.widened_type_with_context(t, None, &mut arena)
    }

    /// `getWidenedTypeWithContext`.
    fn widened_type_with_context(&mut self, t: TypeId, context: Option<usize>, arena: &mut Vec<Context>) -> TypeId {
        if !self.object_flags(t).intersects(ObjectFlags::REQUIRES_WIDENING) {
            return t;
        }
        if context.is_none()
            && let Some(w) = self.widening.widened.get(&t)
        {
            return *w;
        }
        let f = self.flags(t);
        let result = if f.intersects(TypeFlags::ANY | TypeFlags::NULLABLE) {
            Some(self.any)
        } else if self.object_flags(t).intersects(ObjectFlags::OBJECT_LITERAL) {
            Some(self.widened_type_of_object_literal(t, context, arena))
        } else if f.intersects(TypeFlags::UNION) {
            let types = self.ty(t).types().to_vec();
            let union_context = match context {
                Some(c) => c,
                None => {
                    arena.push(Context { siblings: Some(types.clone()), ..Context::default() });
                    arena.len() - 1
                }
            };
            let widened: Vec<TypeId> = types
                .iter()
                .map(|m| if self.flags(*m).intersects(TypeFlags::NULLABLE) { *m } else { self.widened_type_with_context(*m, Some(union_context), arena) })
                .collect();
            let reduction = if widened.iter().any(|m| self.is_empty_object_type(*m)) { UnionReduction::Subtype } else { UnionReduction::Literal };
            Some(self.get_union_type_ex(&widened, reduction, None, None))
        } else if f.intersects(TypeFlags::INTERSECTION) {
            let types = self.ty(t).types().to_vec();
            let widened: Vec<TypeId> = types.iter().map(|m| self.get_widened_type(*m)).collect();
            Some(self.get_intersection_type(&widened, None))
        } else if self.is_array_or_tuple_type(t) {
            let target = self.reference_target(t).expect("an array or tuple is a reference");
            let args = self.type_arguments(t);
            let widened: Vec<TypeId> = args.iter().map(|a| self.get_widened_type(*a)).collect();
            Some(self.create_type_reference(target, widened))
        } else {
            None
        };
        if let Some(r) = result
            && context.is_none()
        {
            self.widening.widened.insert(t, r);
        }
        result.unwrap_or(t)
    }

    /// `getWidenedTypeOfObjectLiteral`.
    fn widened_type_of_object_literal(&mut self, t: TypeId, context: Option<usize>, arena: &mut Vec<Context>) -> TypeId {
        if let Some(c) = context
            && let Some(w) = arena[c].widened.get(&t)
        {
            return *w;
        }
        let mut members: Vec<SymbolId> = Vec::new();
        for p in self.get_properties_of_object_type(t) {
            members.push(self.widened_property(p, context, arena));
        }
        if let Some(c) = context {
            for p in self.properties_of_context(c, arena) {
                let name = self.symbols.get(p).name.clone();
                if !members.iter().any(|m| self.symbols.get(*m).name == name) {
                    members.push(self.undefined_property(p));
                }
            }
        }
        members.sort_by(|a, b| self.compare_symbols(Some(*a), Some(*b)));
        let index_infos: Vec<IndexInfo> = self
            .index_infos_of_type(t)
            .into_iter()
            .map(|i| {
                let value = self.get_widened_type(i.value);
                IndexInfo { value, ..i }
            })
            .collect();
        let symbol = self.ty(t).symbol;
        let result = self.create_anonymous_type(symbol, None);
        let kept = self.object_flags(t) & (ObjectFlags::JS_LITERAL | ObjectFlags::NON_INFERRABLE_TYPE);
        self.types[result.0 as usize].object_flags |= kept;
        self.resolved.insert(result, Rc::new(Resolved { properties: members, call_signatures: Vec::new(), construct_signatures: Vec::new(), index_infos }));
        if let Some(c) = context
            && arena[c].parent.is_some()
        {
            arena[c].widened.insert(t, result);
        }
        result
    }

    /// `getWidenedProperty`.
    fn widened_property(&mut self, p: SymbolId, context: Option<usize>, arena: &mut Vec<Context>) -> SymbolId {
        if !self.symbols.get(p).flags.intersects(SymbolFlags::PROPERTY) {
            return p;
        }
        let original = self.get_type_of_symbol(p);
        let name = self.symbols.get(p).name.clone();
        let child = context.map(|c| child_context(c, &name, arena));
        let widened = self.widened_type_with_context(original, child, arena);
        if widened == original {
            return p;
        }
        self.create_symbol_with_type(p, widened)
    }

    /// `getPropertiesOfContext`: every property of the object literals
    /// among the context's siblings, once by name.
    fn properties_of_context(&mut self, c: usize, arena: &mut Vec<Context>) -> Vec<SymbolId> {
        if let Some(p) = &arena[c].resolved_properties {
            return p.clone();
        }
        let mut names: Vec<(String, SymbolId)> = Vec::new();
        for t in self.siblings_of_context(c, arena) {
            if self.object_flags(t).intersects(ObjectFlags::OBJECT_LITERAL) && !self.object_flags(t).intersects(ObjectFlags::CONTAINS_SPREAD) {
                for p in self.get_properties_of_type(t) {
                    let name = self.symbols.get(p).name.clone();
                    match names.iter_mut().find(|(n, _)| *n == name) {
                        Some(entry) => entry.1 = p,
                        None => names.push((name, p)),
                    }
                }
            }
        }
        let props: Vec<SymbolId> = names.into_iter().map(|(_, p)| p).collect();
        arena[c].resolved_properties = Some(props.clone());
        props
    }

    /// `getSiblingsOfContext`.
    fn siblings_of_context(&mut self, c: usize, arena: &mut Vec<Context>) -> Vec<TypeId> {
        if let Some(s) = &arena[c].siblings {
            return s.clone();
        }
        let parent = arena[c].parent.expect("a root context has its siblings");
        let name = arena[c].property_name.clone();
        let mut siblings = Vec::new();
        for t in self.siblings_of_context(parent, arena) {
            if self.object_flags(t).intersects(ObjectFlags::OBJECT_LITERAL)
                && let Some(p) = self.get_property_of_object_type(t, &name)
            {
                let pt = self.get_type_of_symbol(p);
                siblings.extend(self.distributed(pt));
            }
        }
        arena[c].siblings = Some(siblings.clone());
        siblings
    }

    /// `getUndefinedProperty`.
    fn undefined_property(&mut self, p: SymbolId) -> SymbolId {
        let name = self.symbols.get(p).name.clone();
        if let Some(s) = self.widening.undefined_properties.get(&name) {
            return *s;
        }
        let s = self.create_symbol_with_type(p, self.undefined);
        self.symbols.get_mut(s).flags |= SymbolFlags::OPTIONAL;
        self.widening.undefined_properties.insert(name, s);
        s
    }

    /// `createSymbolWithType`.
    pub(crate) fn create_symbol_with_type(&mut self, s: SymbolId, t: TypeId) -> SymbolId {
        let original = self.symbols.get(s).clone();
        let mut copy = Symbol::new(original.flags | SymbolFlags::TRANSIENT, original.name.clone());
        copy.declarations = original.declarations.clone();
        copy.value_declaration = original.value_declaration;
        copy.parent = original.parent;
        copy.check_flags = original.check_flags & crate::symbol::CheckFlags::READONLY;
        let id = self.symbols.add(copy);
        if let Some(name_type) = self.links.get(&s).and_then(|l| l.name_type) {
            self.links(id).name_type = Some(name_type);
        }
        self.links(id).ty = Some(t);
        id
    }
}

/// `getChildContext`.
fn child_context(c: usize, name: &str, arena: &mut Vec<Context>) -> usize {
    if let Some(i) = arena[c].children.get(name) {
        return *i;
    }
    arena.push(Context { parent: Some(c), property_name: name.to_string(), ..Context::default() });
    let i = arena.len() - 1;
    arena[c].children.insert(name.to_string(), i);
    i
}
