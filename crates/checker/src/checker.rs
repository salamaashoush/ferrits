//! The checker's state and the type constructors everything else is built on:
//! the intrinsic types, literal types and `getUnionType`, ported from
//! `checker.go` with their interning.

use std::cmp::Ordering;

use rustc_hash::FxHashMap;

use crate::binder::{SourceFile, Symbols};
use crate::mapper::{Mapper, MapperId};
use crate::symbol::{Decl, SymbolId};
use crate::types::*;

/// The compiler options that change what a type is.
#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    pub no_unchecked_indexed_access: bool,
}

/// A union's constituents, its origin and its alias, which together name it.
type UnionKey = (Vec<TypeId>, Option<TypeId>, Option<Alias>);

/// One error, at a span of one file.
#[derive(Clone, Debug)]
pub struct Diagnostic {
    pub file: u32,
    pub start: u32,
    pub end: u32,
    pub message: String,
}

/// `ValueSymbolLinks` and `TypeAliasLinks` together: what the checker
/// learned about a symbol, each computed once, on demand.
#[derive(Clone, Debug, Default)]
pub struct SymbolLinks {
    /// The type of the value the symbol declares (`getTypeOfSymbol`).
    pub ty: Option<TypeId>,
    /// The type the symbol declares (`getDeclaredTypeOfSymbol`).
    pub declared: Option<TypeId>,
    /// A type alias's type parameters, filled with its declared type.
    pub type_parameters: Vec<TypeId>,
    /// A symbol made by an instantiation: the one it came from and the
    /// mapper it went through.
    pub target: Option<SymbolId>,
    pub mapper: Option<MapperId>,
    /// A mapped type's property: the literal type it is named by, the key
    /// it was made for, the mapped type it is in and the property of the
    /// modifiers type it copies.
    pub name_type: Option<TypeId>,
    pub key_type: Option<TypeId>,
    pub containing_type: Option<TypeId>,
    pub synthetic_origin: Option<SymbolId>,
}

/// `UnionReduction`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum UnionReduction {
    None,
    Literal,
    Subtype,
}

/// The resolution stack `pushTypeResolution` keeps, so a type that needs
/// itself to be computed is reported as circular instead of overflowing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Resolving {
    Type(SymbolId),
    Declared(SymbolId),
    Members(TypeId),
    Return(SignatureId),
}

pub struct Checker<'a> {
    pub files: Vec<SourceFile<'a>>,
    pub symbols: Symbols,
    pub types: Vec<Type>,
    pub signatures: Vec<Signature>,
    pub mappers: Vec<Mapper>,
    pub links: FxHashMap<SymbolId, SymbolLinks>,
    pub diagnostics: Vec<Diagnostic>,
    pub(crate) resolved: FxHashMap<TypeId, Resolved>,
    pub(crate) resolving: Vec<Resolving>,
    /// Types resolved from type syntax, by the node they were written at.
    pub(crate) node_types: FxHashMap<Decl, TypeId>,
    pub(crate) signature_of: FxHashMap<Decl, SignatureId>,
    literals: FxHashMap<Literal, TypeId>,
    unions: FxHashMap<UnionKey, TypeId>,
    intersections: FxHashMap<(Vec<TypeId>, Option<Alias>), TypeId>,
    pub(crate) references: FxHashMap<(TypeId, Vec<TypeId>), TypeId>,
    pub(crate) tuple_targets: FxHashMap<(Vec<ElementFlags>, bool), TypeId>,
    mapper_ids: FxHashMap<Mapper, MapperId>,
    pub(crate) instantiations: FxHashMap<(TypeId, MapperId), TypeId>,
    /// Anonymous types by their original and their outer type parameters'
    /// values.
    pub(crate) object_instantiations: FxHashMap<(TypeId, Vec<TypeId>), TypeId>,
    pub(crate) signature_instantiations: FxHashMap<(SignatureId, Vec<TypeId>), SignatureId>,
    pub(crate) instantiation_depth: u32,
    pub(crate) outer_params: FxHashMap<Decl, Vec<TypeId>>,
    pub(crate) relation_caches: crate::relater::RelationCaches,
    pub(crate) regular_literals: FxHashMap<TypeId, TypeId>,
    pub(crate) variances: FxHashMap<TypeId, Vec<crate::relater::Variance>>,
    pub(crate) markers: [Option<TypeId>; 3],
    pub(crate) anonymous_by_decl: FxHashMap<(Decl, Vec<SignatureId>, Vec<SignatureId>), TypeId>,
    pub options: Options,
    pub(crate) checked_files: rustc_hash::FxHashSet<u32>,
    /// Function expression bodies waiting to be checked (`checkNodeDeferred`).
    pub(crate) deferred: Vec<Decl>,
    /// The signature each call picked, `None` while it is being resolved.
    pub(crate) resolved_signatures: FxHashMap<Decl, Option<SignatureId>>,
    pub(crate) effects_signatures: FxHashMap<Decl, Option<SignatureId>>,
    pub(crate) flow: crate::flow::FlowCaches,
    _files: std::marker::PhantomData<&'a ()>,

    pub any: TypeId,
    pub error: TypeId,
    pub unknown: TypeId,
    pub undefined: TypeId,
    pub null: TypeId,
    pub string: TypeId,
    pub number: TypeId,
    pub bigint: TypeId,
    pub false_fresh: TypeId,
    pub false_: TypeId,
    pub true_fresh: TypeId,
    pub true_: TypeId,
    pub boolean: TypeId,
    pub es_symbol: TypeId,
    pub void: TypeId,
    pub never: TypeId,
    pub non_primitive: TypeId,
    /// `{}`, the empty object type.
    pub empty_object: TypeId,
    /// The declared type of a `let x;` whose type flow analysis follows,
    /// and of a `let x = []`.
    pub(crate) auto_type: TypeId,
    pub(crate) auto_array_type: TypeId,
    pub(crate) any_array_type: TypeId,
    /// `never` where a loop's incomplete type narrowed to nothing, and
    /// where no path reaches.
    pub(crate) silent_never: TypeId,
    pub(crate) unreachable_never: TypeId,
    /// The type every type parameter is in a permissive instantiation, which
    /// relates to everything both ways.
    pub(crate) wildcard: TypeId,
    pub(crate) no_constraint: TypeId,
    pub(crate) circular_constraint: TypeId,
    pub(crate) string_number_symbol: TypeId,
    pub(crate) generic: crate::generic::GenericCaches,
}

impl<'a> Checker<'a> {
    pub fn new(files: Vec<SourceFile<'a>>) -> Self {
        let symbols = crate::binder::bind(&files);
        let placeholder = TypeId(0);
        let mut c = Checker {
            files,
            symbols,
            types: Vec::new(),
            signatures: Vec::new(),
            mappers: Vec::new(),
            links: FxHashMap::default(),
            diagnostics: Vec::new(),
            resolved: FxHashMap::default(),
            resolving: Vec::new(),
            node_types: FxHashMap::default(),
            signature_of: FxHashMap::default(),
            literals: FxHashMap::default(),
            unions: FxHashMap::default(),
            intersections: FxHashMap::default(),
            references: FxHashMap::default(),
            tuple_targets: FxHashMap::default(),
            mapper_ids: FxHashMap::default(),
            instantiations: FxHashMap::default(),
            signature_instantiations: FxHashMap::default(),
            object_instantiations: FxHashMap::default(),
            instantiation_depth: 0,
            outer_params: FxHashMap::default(),
            relation_caches: crate::relater::RelationCaches::default(),
            regular_literals: FxHashMap::default(),
            variances: FxHashMap::default(),
            markers: [None, None, None],
            anonymous_by_decl: FxHashMap::default(),
            options: Options::default(),
            checked_files: rustc_hash::FxHashSet::default(),
            deferred: Vec::new(),
            resolved_signatures: FxHashMap::default(),
            effects_signatures: FxHashMap::default(),
            flow: crate::flow::FlowCaches::default(),
            _files: std::marker::PhantomData,
            any: placeholder,
            error: placeholder,
            unknown: placeholder,
            undefined: placeholder,
            null: placeholder,
            string: placeholder,
            number: placeholder,
            bigint: placeholder,
            false_fresh: placeholder,
            false_: placeholder,
            true_fresh: placeholder,
            true_: placeholder,
            boolean: placeholder,
            es_symbol: placeholder,
            void: placeholder,
            never: placeholder,
            non_primitive: placeholder,
            empty_object: placeholder,
            auto_type: placeholder,
            auto_array_type: placeholder,
            any_array_type: placeholder,
            silent_never: placeholder,
            unreachable_never: placeholder,
            wildcard: placeholder,
            no_constraint: placeholder,
            circular_constraint: placeholder,
            string_number_symbol: placeholder,
            generic: crate::generic::GenericCaches::default(),
        };
        // In the order `checker.go` makes them, which is the order the
        // intrinsics sort in where their flags agree.
        c.any = c.intrinsic(TypeFlags::ANY, "any");
        c.error = c.intrinsic(TypeFlags::ANY, "error");
        c.unknown = c.intrinsic(TypeFlags::UNKNOWN, "unknown");
        c.undefined = c.intrinsic(TypeFlags::UNDEFINED, "undefined");
        c.null = c.intrinsic(TypeFlags::NULL, "null");
        c.string = c.intrinsic(TypeFlags::STRING, "string");
        c.number = c.intrinsic(TypeFlags::NUMBER, "number");
        c.bigint = c.intrinsic(TypeFlags::BIG_INT, "bigint");
        c.false_fresh = c.add(Type::new(TypeFlags::BOOLEAN_LITERAL, TypeData::Literal { value: Literal::Bool(false), fresh: None, regular: None }));
        c.false_ = c.add(Type::new(TypeFlags::BOOLEAN_LITERAL, TypeData::Literal { value: Literal::Bool(false), fresh: None, regular: None }));
        c.link_fresh(c.false_, c.false_fresh);
        c.true_fresh = c.add(Type::new(TypeFlags::BOOLEAN_LITERAL, TypeData::Literal { value: Literal::Bool(true), fresh: None, regular: None }));
        c.true_ = c.add(Type::new(TypeFlags::BOOLEAN_LITERAL, TypeData::Literal { value: Literal::Bool(true), fresh: None, regular: None }));
        c.link_fresh(c.true_, c.true_fresh);
        c.boolean = c.get_union_type(&[c.false_, c.true_]);
        c.es_symbol = c.intrinsic(TypeFlags::ES_SYMBOL, "symbol");
        c.void = c.intrinsic(TypeFlags::VOID, "void");
        c.never = c.intrinsic(TypeFlags::NEVER, "never");
        c.non_primitive = c.intrinsic(TypeFlags::NON_PRIMITIVE, "object");
        c.empty_object = c.add(Type::new(TypeFlags::OBJECT, TypeData::Object(ObjectKind::Anonymous { mapper: None, decl: None, target: None })));
        c.types[c.empty_object.0 as usize].object_flags = ObjectFlags::ANONYMOUS;
        c.resolved.insert(c.empty_object, Resolved::default());
        c.auto_type = c.intrinsic(TypeFlags::ANY, "any");
        c.types[c.auto_type.0 as usize].object_flags = ObjectFlags::NON_INFERRABLE_TYPE;
        c.silent_never = c.intrinsic(TypeFlags::NEVER, "never");
        c.wildcard = c.intrinsic(TypeFlags::ANY, "any");
        c.no_constraint = c.add(Type::new(TypeFlags::OBJECT, TypeData::Object(ObjectKind::Anonymous { mapper: None, decl: None, target: None })));
        c.circular_constraint = c.add(Type::new(TypeFlags::OBJECT, TypeData::Object(ObjectKind::Anonymous { mapper: None, decl: None, target: None })));
        c.string_number_symbol = c.get_union_type(&[c.string, c.number, c.es_symbol]);
        c.unreachable_never = c.intrinsic(TypeFlags::NEVER, "never");
        c.any_array_type = c.create_array_type(c.any, false);
        c.auto_array_type = c.create_array_type(c.auto_type, false);
        if c.auto_array_type == c.any_array_type {
            c.auto_array_type = c.add(Type::new(TypeFlags::OBJECT, TypeData::Object(ObjectKind::Anonymous { mapper: None, decl: None, target: None })));
        }
        c
    }

    pub(crate) fn add(&mut self, t: Type) -> TypeId {
        let id = TypeId(self.types.len() as u32);
        self.types.push(t);
        id
    }

    pub fn ty(&self, id: TypeId) -> &Type {
        &self.types[id.0 as usize]
    }

    pub fn flags(&self, id: TypeId) -> TypeFlags {
        self.types[id.0 as usize].flags
    }

    pub fn object_flags(&self, id: TypeId) -> ObjectFlags {
        self.types[id.0 as usize].object_flags
    }

    fn intrinsic(&mut self, flags: TypeFlags, name: &'static str) -> TypeId {
        self.add(Type::new(flags, TypeData::Intrinsic { name }))
    }

    fn link_fresh(&mut self, regular: TypeId, fresh: TypeId) {
        if let TypeData::Literal { fresh: f, regular: r, .. } = &mut self.types[regular.0 as usize].data {
            *f = Some(fresh);
            *r = Some(regular);
        }
        if let TypeData::Literal { fresh: f, regular: r, .. } = &mut self.types[fresh.0 as usize].data {
            *f = Some(fresh);
            *r = Some(regular);
        }
    }

    pub fn error_at(&mut self, decl_file: u32, span: oxc_span::Span, message: impl Into<String>) {
        self.diagnostics.push(Diagnostic { file: decl_file, start: span.start, end: span.end, message: message.into() });
    }

    pub fn mapper(&mut self, m: Mapper) -> MapperId {
        if let Some(id) = self.mapper_ids.get(&m) {
            return *id;
        }
        let id = MapperId(self.mappers.len() as u32);
        self.mappers.push(m.clone());
        self.mapper_ids.insert(m, id);
        id
    }

    pub fn add_signature(&mut self, s: Signature) -> SignatureId {
        let id = SignatureId(self.signatures.len() as u32);
        self.signatures.push(s);
        id
    }

    pub fn signature(&self, id: SignatureId) -> &Signature {
        &self.signatures[id.0 as usize]
    }

    pub fn links(&mut self, s: SymbolId) -> &mut SymbolLinks {
        self.links.entry(s).or_default()
    }

    /// `pushTypeResolution`: false where `what` is already being resolved,
    /// which is a circularity the caller reports.
    pub(crate) fn push_resolution(&mut self, what: Resolving) -> bool {
        if self.resolving.contains(&what) {
            return false;
        }
        self.resolving.push(what);
        true
    }

    pub(crate) fn pop_resolution(&mut self) {
        self.resolving.pop();
    }

    // ------------------------------------------------------------- literals

    /// The regular literal type of a value; `get_fresh_literal` is the one an
    /// expression has before it widens.
    pub fn get_literal_type(&mut self, value: Literal) -> TypeId {
        if let Literal::Bool(b) = value {
            return if b { self.true_ } else { self.false_ };
        }
        if let Some(id) = self.literals.get(&value) {
            return *id;
        }
        let flags = match &value {
            Literal::Str(_) => TypeFlags::STRING_LITERAL,
            Literal::Num(_) => TypeFlags::NUMBER_LITERAL,
            Literal::BigInt(_) => TypeFlags::BIG_INT_LITERAL,
            Literal::Bool(_) => TypeFlags::BOOLEAN_LITERAL,
        };
        let regular = self.add(Type::new(flags, TypeData::Literal { value: value.clone(), fresh: None, regular: None }));
        let fresh = self.add(Type::new(flags, TypeData::Literal { value: value.clone(), fresh: None, regular: None }));
        self.link_fresh(regular, fresh);
        self.literals.insert(value, regular);
        regular
    }

    pub fn get_fresh_literal(&self, t: TypeId) -> TypeId {
        match &self.ty(t).data {
            TypeData::Literal { fresh: Some(f), .. } => *f,
            _ => t,
        }
    }

    pub fn get_regular_type(&self, t: TypeId) -> TypeId {
        match &self.ty(t).data {
            TypeData::Literal { regular: Some(r), .. } => *r,
            _ => t,
        }
    }

    pub fn is_fresh_literal(&self, t: TypeId) -> bool {
        matches!(&self.ty(t).data, TypeData::Literal { fresh: Some(f), .. } if *f == t)
    }

    // --------------------------------------------------------------- unions

    pub fn get_union_type(&mut self, types: &[TypeId]) -> TypeId {
        self.get_union_type_ex(types, UnionReduction::Literal, None, None)
    }

    pub fn get_union_type_ex(&mut self, types: &[TypeId], reduction: UnionReduction, alias: Option<Alias>, origin: Option<TypeId>) -> TypeId {
        match types {
            [] => return self.never,
            [one] => return *one,
            _ => {}
        }
        let (mut set, includes) = self.add_types_to_union(types);
        if reduction != UnionReduction::None {
            if includes.intersects(TypeFlags::ANY_OR_UNKNOWN) {
                if includes.intersects(TypeFlags::ANY) {
                    return if includes.intersects(TypeFlags::INCLUDES_ERROR) { self.error } else { self.any };
                }
                return self.unknown;
            }
            if includes.intersects(TypeFlags::ENUM | TypeFlags::LITERAL | TypeFlags::UNIQUE_ES_SYMBOL | TypeFlags::TEMPLATE_LITERAL | TypeFlags::STRING_MAPPING)
                || (includes.intersects(TypeFlags::VOID) && includes.intersects(TypeFlags::UNDEFINED))
            {
                self.remove_redundant_literal_types(&mut set, includes, reduction == UnionReduction::Subtype);
            }
            if reduction == UnionReduction::Subtype {
                set = self.remove_subtypes(set);
            }
            if set.is_empty() {
                if includes.intersects(TypeFlags::NULL) {
                    return self.null;
                }
                if includes.intersects(TypeFlags::UNDEFINED) {
                    return self.undefined;
                }
                return self.never;
            }
        }
        let mut object_flags = if includes.intersects(TypeFlags::NOT_PRIMITIVE_UNION) { ObjectFlags::NONE } else { ObjectFlags::PRIMITIVE_UNION };
        if includes.intersects(TypeFlags::INTERSECTION) {
            object_flags |= ObjectFlags::CONTAINS_INTERSECTIONS;
        }
        self.get_union_type_from_sorted_list(set, object_flags, alias, origin)
    }

    pub(crate) fn get_union_type_from_sorted_list(&mut self, types: Vec<TypeId>, object_flags: ObjectFlags, alias: Option<Alias>, origin: Option<TypeId>) -> TypeId {
        match types.as_slice() {
            [] => return self.never,
            [one] => return *one,
            _ => {}
        }
        let key = (types.clone(), origin, alias.clone());
        if let Some(id) = self.unions.get(&key) {
            return *id;
        }
        let mut flags = TypeFlags::UNION;
        if types.len() == 2
            && self.flags(types[0]).intersects(TypeFlags::BOOLEAN_LITERAL)
            && self.flags(types[1]).intersects(TypeFlags::BOOLEAN_LITERAL)
        {
            flags |= TypeFlags::BOOLEAN;
        }
        let propagated = self.propagating_flags(&types);
        let mut t = Type::new(flags, TypeData::Union { types, origin });
        t.object_flags = object_flags | propagated;
        t.alias = alias;
        let id = self.add(t);
        self.unions.insert(key, id);
        id
    }

    fn propagating_flags(&self, types: &[TypeId]) -> ObjectFlags {
        let mut out = ObjectFlags::NONE;
        for t in types {
            out |= self.object_flags(*t) & ObjectFlags::PROPAGATING_FLAGS;
        }
        out
    }

    /// `addTypesToUnion`: the constituents flattened, `never` dropped, sorted
    /// by `CompareTypes` and deduplicated, and what they include.
    fn add_types_to_union(&self, source: &[TypeId]) -> (Vec<TypeId>, TypeFlags) {
        let mut out = Vec::with_capacity(source.len());
        let mut includes = TypeFlags::NONE;
        let add = |t: TypeId, out: &mut Vec<TypeId>, includes: &mut TypeFlags| {
            let flags = self.flags(t);
            if flags.intersects(TypeFlags::NEVER) {
                return;
            }
            *includes |= flags & TypeFlags::INCLUDES_MASK;
            if flags.intersects(TypeFlags::INSTANTIABLE) {
                *includes |= TypeFlags::INCLUDES_INSTANTIABLE;
            }
            if t == self.error {
                *includes |= TypeFlags::INCLUDES_ERROR;
            }
            out.push(t);
        };
        let mut last = None;
        for &t in source {
            if Some(t) == last {
                continue;
            }
            let ty = self.ty(t);
            if let TypeData::Union { types, origin } = &ty.data {
                if ty.alias.is_some() || origin.is_some() {
                    includes |= TypeFlags::UNION;
                }
                for &m in types {
                    add(m, &mut out, &mut includes);
                }
            } else {
                add(t, &mut out, &mut includes);
            }
            last = Some(t);
        }
        out.sort_by(|a, b| self.compare_types(*a, *b));
        out.dedup();
        (out, includes)
    }

    fn remove_redundant_literal_types(&self, types: &mut Vec<TypeId>, includes: TypeFlags, reduce_void_undefined: bool) {
        let all = types.clone();
        types.retain(|&t| {
            let flags = self.flags(t);
            let remove = (flags.intersects(TypeFlags::STRING_LITERAL | TypeFlags::TEMPLATE_LITERAL | TypeFlags::STRING_MAPPING)
                && includes.intersects(TypeFlags::STRING))
                || (flags.intersects(TypeFlags::NUMBER_LITERAL) && includes.intersects(TypeFlags::NUMBER))
                || (flags.intersects(TypeFlags::BIG_INT_LITERAL) && includes.intersects(TypeFlags::BIG_INT))
                || (flags.intersects(TypeFlags::UNIQUE_ES_SYMBOL) && includes.intersects(TypeFlags::ES_SYMBOL))
                || (reduce_void_undefined && flags.intersects(TypeFlags::UNDEFINED) && includes.intersects(TypeFlags::VOID))
                || (self.is_fresh_literal(t) && all.contains(&self.get_regular_type(t)));
            !remove
        });
    }

    /// `removeSubtypes`: every constituent a strict subtype of another goes.
    fn remove_subtypes(&mut self, types: Vec<TypeId>) -> Vec<TypeId> {
        let mut kept = types;
        let mut i = kept.len();
        while i > 0 {
            i -= 1;
            let source = kept[i];
            let removable = kept.iter().any(|&target| {
                target != source && self.is_type_strict_subtype_of(source, target)
            });
            if removable {
                kept.remove(i);
            }
        }
        kept
    }

    // -------------------------------------------------------- intersections

    /// `getIntersectionType`, reduced the ways that change what prints:
    /// flattening, `never` and `any` absorbing, primitives of disjoint
    /// domains reducing to `never`, and duplicates.
    pub fn get_intersection_type(&mut self, types: &[TypeId], alias: Option<Alias>) -> TypeId {
        let mut set: Vec<TypeId> = Vec::new();
        let mut includes = TypeFlags::NONE;
        for &t in types {
            let members: Vec<TypeId> = match &self.ty(t).data {
                TypeData::Intersection { types } => types.clone(),
                _ => vec![t],
            };
            for m in members {
                let f = self.flags(m);
                includes |= f & TypeFlags::INCLUDES_MASK;
                if f.intersects(TypeFlags::UNKNOWN) {
                    continue;
                }
                if !set.contains(&m) {
                    set.push(m);
                }
            }
        }
        if includes.intersects(TypeFlags::NEVER) {
            return self.never;
        }
        if includes.intersects(TypeFlags::ANY) {
            return self.any;
        }
        let disjoint = [TypeFlags::STRING_LIKE, TypeFlags::NUMBER_LIKE, TypeFlags::BIG_INT_LIKE, TypeFlags::BOOLEAN_LIKE, TypeFlags::ES_SYMBOL_LIKE, TypeFlags::VOID_LIKE, TypeFlags::NULL];
        let domains = disjoint.iter().filter(|d| includes.intersects(**d)).count();
        if domains > 1 || (domains == 1 && includes.intersects(TypeFlags::NON_PRIMITIVE)) {
            return self.never;
        }
        if set.is_empty() {
            return self.unknown;
        }
        if set.len() == 1 {
            return set[0];
        }
        // A union among them distributes: `(A | B) & C` is `(A & C) | (B & C)`.
        if let Some(at) = set.iter().position(|t| self.flags(*t).intersects(TypeFlags::UNION)) {
            let union = set[at];
            let members = self.ty(union).types().to_vec();
            let mut parts = Vec::new();
            for m in members {
                let mut with = set.clone();
                with[at] = m;
                parts.push(self.get_intersection_type(&with, None));
            }
            return self.get_union_type_ex(&parts, UnionReduction::Literal, alias, None);
        }
        set.sort_by(|a, b| self.compare_types(*a, *b));
        let key = (set.clone(), alias.clone());
        if let Some(id) = self.intersections.get(&key) {
            return *id;
        }
        let propagated = self.propagating_flags(&set);
        let mut t = Type::new(TypeFlags::INTERSECTION, TypeData::Intersection { types: set });
        t.object_flags = propagated;
        t.alias = alias;
        let id = self.add(t);
        self.intersections.insert(key, id);
        id
    }

    // ------------------------------------------------------------- ordering

    /// `CompareTypes`: the order a union's constituents are kept in, which is
    /// the order `typeToString` prints them.
    pub fn compare_types(&self, a: TypeId, b: TypeId) -> Ordering {
        if a == b {
            return Ordering::Equal;
        }
        let (t1, t2) = (self.ty(a), self.ty(b));
        let order = |t: &Type| -> u32 {
            if t.flags.intersects(TypeFlags::ENUM_LITERAL | TypeFlags::ENUM) && !t.flags.intersects(TypeFlags::UNION) {
                TypeFlags::ENUM.bits()
            } else {
                t.flags.bits()
            }
        };
        let c = order(t1).cmp(&order(t2));
        if c != Ordering::Equal {
            return c;
        }
        let c = self.compare_type_names(t1, t2);
        if c != Ordering::Equal {
            return c;
        }
        let c = match (&t1.data, &t2.data) {
            (TypeData::Object(k1), TypeData::Object(k2)) => {
                let c = self.compare_symbols(t1.symbol, t2.symbol);
                if c != Ordering::Equal {
                    return c;
                }
                match (k1, k2) {
                    (ObjectKind::Reference { target: x, args: xa }, ObjectKind::Reference { target: y, args: ya }) => {
                        let c = self.compare_tuple_targets(*x, *y);
                        if c != Ordering::Equal { c } else { self.compare_type_lists(xa, ya) }
                    }
                    (ObjectKind::Reference { .. }, _) => Ordering::Less,
                    (_, ObjectKind::Reference { .. }) => Ordering::Greater,
                    _ => (t1.object_flags & ObjectFlags::OBJECT_TYPE_KIND_MASK)
                        .bits()
                        .cmp(&(t2.object_flags & ObjectFlags::OBJECT_TYPE_KIND_MASK).bits()),
                }
            }
            (TypeData::Union { types: x, origin: ox }, TypeData::Union { types: y, origin: oy }) => match (ox, oy) {
                (None, None) => self.compare_type_lists(x, y),
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(o1), Some(o2)) => self.compare_types(*o1, *o2),
            },
            (TypeData::Intersection { types: x }, TypeData::Intersection { types: y }) => self.compare_type_lists(x, y),
            (TypeData::Literal { value: Literal::Str(x), .. }, TypeData::Literal { value: Literal::Str(y), .. }) => x.cmp(y),
            (TypeData::Literal { value: Literal::Num(x), .. }, TypeData::Literal { value: Literal::Num(y), .. }) => {
                f64::from_bits(*x).partial_cmp(&f64::from_bits(*y)).unwrap_or(Ordering::Equal)
            }
            (TypeData::Literal { value: Literal::Bool(x), .. }, TypeData::Literal { value: Literal::Bool(y), .. }) => x.cmp(y),
            (TypeData::Literal { value: Literal::BigInt(x), .. }, TypeData::Literal { value: Literal::BigInt(y), .. }) => x.cmp(y),
            (TypeData::TypeParameter { .. }, TypeData::TypeParameter { .. }) => self.compare_symbols(t1.symbol, t2.symbol),
            (TypeData::Index { target: x }, TypeData::Index { target: y }) => self.compare_types(*x, *y),
            (TypeData::IndexedAccess { object: o1, index: i1 }, TypeData::IndexedAccess { object: o2, index: i2 }) => {
                self.compare_types(*o1, *o2).then_with(|| self.compare_types(*i1, *i2))
            }
            _ => Ordering::Equal,
        };
        if c != Ordering::Equal {
            return c;
        }
        a.0.cmp(&b.0)
    }

    fn compare_tuple_targets(&self, x: TypeId, y: TypeId) -> Ordering {
        match (&self.ty(x).data, &self.ty(y).data) {
            (
                TypeData::Object(ObjectKind::TupleTarget { element_flags: f1, readonly: r1, .. }),
                TypeData::Object(ObjectKind::TupleTarget { element_flags: f2, readonly: r2, .. }),
            ) => r1
                .cmp(r2)
                .then_with(|| f1.len().cmp(&f2.len()))
                .then_with(|| f1.iter().map(|f| f.bits()).cmp(f2.iter().map(|f| f.bits()))),
            _ => Ordering::Equal,
        }
    }

    fn compare_type_lists(&self, x: &[TypeId], y: &[TypeId]) -> Ordering {
        x.len().cmp(&y.len()).then_with(|| {
            for (a, b) in x.iter().zip(y) {
                let c = self.compare_types(*a, *b);
                if c != Ordering::Equal {
                    return c;
                }
            }
            Ordering::Equal
        })
    }

    fn type_name_symbol(&self, t: &Type) -> Option<SymbolId> {
        if let Some(a) = &t.alias {
            return Some(a.symbol);
        }
        if t.flags.intersects(TypeFlags::TYPE_PARAMETER | TypeFlags::STRING_MAPPING)
            || t.object_flags.intersects(ObjectFlags::CLASS_OR_INTERFACE | ObjectFlags::REFERENCE)
        {
            return t.symbol;
        }
        None
    }

    fn compare_type_names(&self, t1: &Type, t2: &Type) -> Ordering {
        match (self.type_name_symbol(t1), self.type_name_symbol(t2)) {
            (a, b) if a == b => match (&t1.alias, &t2.alias) {
                (Some(x), Some(y)) => self.compare_type_lists(&x.args, &y.args),
                _ => Ordering::Equal,
            },
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (Some(a), Some(b)) => self.symbols.get(a).name.cmp(&self.symbols.get(b).name),
            (None, None) => Ordering::Equal,
        }
    }

    /// `compareSymbols`: by name, then by where the first declaration is.
    pub(crate) fn compare_symbols(&self, a: Option<SymbolId>, b: Option<SymbolId>) -> Ordering {
        match (a, b) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (Some(a), Some(b)) if a == b => Ordering::Equal,
            (Some(a), Some(b)) => {
                let (s1, s2) = (self.symbols.get(a), self.symbols.get(b));
                s1.name.cmp(&s2.name).then_with(|| {
                    let d1 = s1.declarations.first();
                    let d2 = s2.declarations.first();
                    match (d1, d2) {
                        (Some(d1), Some(d2)) => d1
                            .file
                            .cmp(&d2.file)
                            .then_with(|| self.node_start(*d1).cmp(&self.node_start(*d2))),
                        _ => Ordering::Equal,
                    }
                })
            }
        }
    }

    pub(crate) fn node_start(&self, d: Decl) -> u32 {
        use oxc_span::GetSpan;
        self.files[d.file as usize].semantic.nodes().kind(d.node).span().start
    }
}
