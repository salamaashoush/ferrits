//! The checker's state and the type constructors everything else is built on:
//! the intrinsic types, literal types and `getUnionType`, ported from
//! `checker.go` with their interning.

use std::rc::Rc;
use std::cmp::Ordering;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::binder::{SourceFile, Symbols};
use crate::mapper::{Mapper, MapperId};
use crate::symbol::{Decl, SymbolId};
use crate::types::*;

/// The compiler options that change what a type is.
#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
    pub no_unchecked_indexed_access: bool,
    pub no_implicit_any: bool,
    pub strict_property_initialization: bool,
    /// A compiler's reading of an assertion call that leaves a reference
    /// `never`: the value is still there once the call returns, the
    /// assertion having held over a value a cast lied about. `tsc` narrows
    /// to `never`, and a type checker may; a compiler has to emit the read.
    pub assertions_keep_impossible: bool,
    /// The false branch of a brand test the platform declares reads as the
    /// test it is at run time. `ArrayBuffer.isView` keeps the object literal
    /// types that have the brand's shape, which may hold the brand or only
    /// look like it and which `tsc` removes; `Array.isArray` removes every
    /// array, a `readonly` one included, which `tsc` keeps.
    pub brand_tests_keep_lookalikes: bool,
    /// The program makes `String` objects, so a `string & L` may be one: its
    /// object half is the value's own properties rather than a tag, and a
    /// `typeof` test keeps it in the object branch as well as the string one,
    /// where `tsc` treats the half as a tag and keeps it in the second alone.
    pub string_objects: bool,
    /// A variable a closure assigns starts at its declared type rather than
    /// at its initializer's: `let r: T | undefined = undefined`, set by a
    /// callback the body awaits, is `never` after `if (!r) return` to `tsc`
    /// and a `T` at run time, which is the read a compiler emits.
    pub closure_assignments_keep_declared: bool,
}

/// `getTupleKey`: a tuple target's element kinds, whether it is readonly
/// and its labels.
pub(crate) type TupleKey = (Vec<ElementFlags>, bool, Vec<Option<String>>);

/// A union's constituents, its origin and its alias, which together name it
/// (`getUnionKey`): an origin that is a union or an intersection is keyed by
/// its members, since one is made afresh each time the union is asked for.
type UnionKey = (Vec<TypeId>, OriginKey, Option<Alias>);

#[derive(Clone, PartialEq, Eq, Hash)]
enum OriginKey {
    None,
    Union,
    Intersection,
    Other(TypeId, Vec<TypeId>),
}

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
    /// What an assignment to it may store, apart from `ty` only for a
    /// setter annotated apart from its getter (`getWriteTypeOfSymbol`).
    pub write_ty: Option<TypeId>,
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
    /// A reverse mapped type's property: the source property's type, the
    /// mapped type and the constraint it is reversed through.
    pub reverse_mapped: Option<(TypeId, TypeId, TypeId)>,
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
    Return(SignatureId),
    BaseTypes(TypeId),
    BaseConstructor(TypeId),
    TypeArguments(TypeId),
}

pub struct Checker<'a> {
    pub files: Vec<SourceFile<'a>>,
    pub(crate) file_by_name: FxHashMap<String, crate::symbol::FileId>,
    pub(crate) file_by_path: FxHashMap<String, crate::symbol::FileId>,
    /// What the host resolved each file's specifiers to, where it is the
    /// one that resolves modules (`resolveExternalModuleName`).
    pub module_resolutions: FxHashMap<(crate::symbol::FileId, String), crate::symbol::FileId>,
    pub symbols: Symbols,
    pub types: Vec<Type>,
    pub signatures: Vec<Signature>,
    pub mappers: Vec<Mapper>,
    /// `couldContainTypeVariables` per type, where the answer cannot change:
    /// the Go source keeps it in the type's object flags.
    pub(crate) could_contain: FxHashMap<TypeId, bool>,
    pub links: FxHashMap<SymbolId, SymbolLinks>,
    pub diagnostics: Vec<Diagnostic>,
    pub(crate) resolved: FxHashMap<TypeId, Rc<Resolved>>,
    /// `resolvedBaseTypes` of classes and interfaces, and the bases found so
    /// far for one being resolved.
    pub(crate) base_types: FxHashMap<TypeId, Vec<TypeId>>,
    pub(crate) base_types_partial: FxHashMap<TypeId, Vec<TypeId>>,
    /// `resolvedBaseConstructorType`.
    pub(crate) base_constructor_types: FxHashMap<TypeId, TypeId>,
    /// `unresolvedSymbols` by dotted path, and `errorTypes` by alias.
    pub(crate) unresolved_symbols: FxHashMap<String, SymbolId>,
    /// `regularType` of unions.
    pub(crate) regular_unions: FxHashMap<TypeId, TypeId>,
    /// The aliases among the globals, the candidates `getSymbolTableAliases`
    /// gives for the global table.
    pub(crate) global_aliases: Vec<SymbolId>,
    pub(crate) global_aliases_known: bool,
    pub(crate) error_types: FxHashMap<Alias, TypeId>,
    /// Per file, the scope each scope-creating node creates.
    pub(crate) created_scopes: FxHashMap<crate::symbol::FileId, FxHashMap<oxc_syntax::node::NodeId, oxc_syntax::scope::ScopeId>>,
    /// `typeResolutions`: what is being resolved, and whether it has met
    /// itself since it started.
    pub(crate) resolving: Vec<(Resolving, bool)>,
    /// `resolutionStart`: the stack below it belongs to a resolution a call
    /// or a variance measurement set aside.
    pub(crate) resolution_start: usize,
    /// Types whose members are being resolved, which `tsc` never needs: a
    /// guard against a member list that reaches itself.
    pub(crate) resolving_members: Vec<TypeId>,
    /// Types resolved from type syntax, by the node they were written at.
    pub(crate) node_types: FxHashMap<Decl, TypeId>,
    /// Every expression checked, by its node, for `getTypeOfNode`.
    pub(crate) expressions: FxHashMap<Decl, &'a oxc_ast::ast::Expression<'a>>,
    pub(crate) signature_of: FxHashMap<Decl, SignatureId>,
    literals: FxHashMap<Literal, TypeId>,
    unions: FxHashMap<UnionKey, TypeId>,
    json_cell: Option<TypeId>,
    intersections: FxHashMap<(Vec<TypeId>, Option<Alias>), TypeId>,
    pub(crate) references: FxHashMap<(TypeId, Vec<TypeId>), TypeId>,
    /// The deferred reference each array, tuple or reference node resolved
    /// to (`typeNodeLinks.resolvedType`), which its instantiations are made
    /// from and keyed by.
    pub(crate) deferred_references: FxHashMap<Decl, TypeId>,
    pub(crate) tuple_targets: FxHashMap<TupleKey, TypeId>,
    mapper_ids: FxHashMap<Mapper, MapperId>,
    pub(crate) active_mappers: Vec<MapperId>,
    pub(crate) active_mapper_caches: Vec<FxHashMap<TypeId, TypeId>>,
    pub(crate) instantiation_count: u32,
    /// Anonymous types by their original and their outer type parameters'
    /// values.
    pub(crate) object_instantiations: FxHashMap<(TypeId, Vec<TypeId>, Option<Alias>), TypeId>,
    pub(crate) signature_instantiations: FxHashMap<(SignatureId, Vec<TypeId>), SignatureId>,
    pub(crate) instantiation_depth: u32,
    pub(crate) outer_params: FxHashMap<Decl, Vec<TypeId>>,
    pub(crate) relation_caches: crate::relater::RelationCaches,
    pub(crate) regular_literals: FxHashMap<TypeId, TypeId>,
    pub(crate) widening: crate::widening::WideningCaches,
    pub(crate) enums: crate::enums::EnumCaches,
    pub(crate) inference: crate::inference::InferenceArena,
    pub(crate) markers: [Option<TypeId>; 3],
    pub(crate) anonymous_by_decl: FxHashMap<(Decl, Vec<SignatureId>, Vec<SignatureId>), TypeId>,
    pub options: Options,
    /// The files a default import names the module itself of where they
    /// export no default, which is `allowSyntheticDefaultImports` for a
    /// CommonJS module: the host's builtins written as source.
    pub synthetic_default: rustc_hash::FxHashSet<crate::FileId>,
    /// Set for the length of a host's tests-only narrowing query.
    pub(crate) stores_keep_declared: bool,
    pub(crate) checked_files: rustc_hash::FxHashSet<u32>,
    /// Function expression bodies waiting to be checked (`checkNodeDeferred`).
    pub(crate) deferred: Vec<Decl>,
    pub(crate) deferred_seen: FxHashSet<Decl>,
    /// `NodeCheckFlagsContextChecked`.
    pub(crate) context_checked: FxHashSet<Decl>,
    /// `checkComputedPropertyName`'s answer per name.
    pub(crate) computed_names: FxHashMap<Decl, TypeId>,
    /// `contextualInfos`: contextual types pushed for a node, a cache or an
    /// override of what its position would say.
    pub(crate) contextual_infos: Vec<crate::contextual::ContextualInfo>,
    /// `inferenceContextInfos`: the inference under way for the nodes below
    /// each.
    pub(crate) inference_context_infos: Vec<crate::contextual::InferenceContextInfo>,
    pub(crate) discriminated_contextual_types: FxHashMap<(Decl, TypeId), TypeId>,
    /// `contextFreeTypes`.
    pub(crate) context_free_types: FxHashMap<Decl, TypeId>,
    /// `NodeFlagsContainsThis`: the functions whose own `this` is read, for
    /// the files scanned so far.
    pub(crate) contains_this: FxHashSet<Decl>,
    pub(crate) this_scanned: FxHashSet<u32>,
    /// `isolatedSignatureType`.
    pub(crate) isolated_signature_types: FxHashMap<SignatureId, TypeId>,
    pub(crate) any_signature: SignatureId,
    pub(crate) unknown_signature: SignatureId,
    /// `resolvingSignature`: what a call answers while it is being resolved,
    /// and what a deferred generic call answers.
    pub(crate) resolving_signature: SignatureId,
    pub(crate) silent_never_signature: SignatureId,
    /// `anyFunctionType`: a context sensitive function skipped by inference.
    pub(crate) any_function_type: TypeId,
    /// `optionalType`: the `undefined` an access inside an optional chain
    /// carries until the chain ends.
    pub(crate) optional_type: TypeId,
    /// `createUnionSignature`'s answers, by the signatures united.
    pub(crate) union_signatures: FxHashMap<Vec<SignatureId>, SignatureId>,
    /// Late-bound members by container and static side.
    pub(crate) late_bound: FxHashMap<(SymbolId, bool), Vec<SymbolId>>,
    pub(crate) awaited_caches: crate::awaited::AwaitedCaches,
    pub(crate) type_parameter_defaults: FxHashMap<TypeId, crate::declared::DefaultState>,
    /// `instantiateTypeWithAlias`'s answers, by type, mapper and alias.
    pub(crate) alias_instantiations: FxHashMap<(TypeId, MapperId, Alias), TypeId>,
    /// `uniqueESSymbolTypes`.
    pub(crate) unique_symbols: FxHashMap<SymbolId, TypeId>,
    /// `resolvedSymbol` of an access expression: the property it read.
    pub(crate) resolved_symbols: FxHashMap<Decl, SymbolId>,
    /// The signature each call picked, `None` while it is being resolved.
    pub(crate) resolved_signatures: FxHashMap<Decl, Option<SignatureId>>,
    /// For a call of a callee with several signatures, the position among
    /// them of the one it resolved to.
    pub(crate) chosen_overloads: FxHashMap<Decl, usize>,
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
    /// `nonInferrableAnyType`: a binding pattern's unannotated name, which
    /// inference does not take a candidate from.
    pub(crate) non_inferrable_any: TypeId,
    /// `patternForType`: the pattern a pattern's implied type came from.
    pub(crate) pattern_for_type: FxHashMap<TypeId, (crate::symbol::FileId, oxc_syntax::node::NodeId)>,
    /// `iterationTypesCache`, keyed by the type and the cached use flags.
    pub(crate) iteration_types_cache: FxHashMap<(TypeId, u32), crate::iteration::IterationTypes>,
    /// `NodeCheckFlagsInCheckIdentifier`: the references whose destructured
    /// parent type is being asked for.
    pub(crate) in_check_identifier: rustc_hash::FxHashSet<crate::symbol::Decl>,
    /// `contextualBindingPatterns`: the patterns whose implied types are
    /// being computed.
    pub(crate) contextual_binding_patterns: Vec<(crate::symbol::FileId, &'a oxc_ast::ast::BindingPattern<'a>)>,
    /// `never` where a loop's incomplete type narrowed to nothing, and
    /// where no path reaches.
    pub(crate) silent_never: TypeId,
    pub(crate) implicit_never: TypeId,
    pub(crate) unreachable_never: TypeId,
    /// The type every type parameter is in a permissive instantiation, which
    /// relates to everything both ways.
    pub(crate) wildcard: TypeId,
    pub(crate) no_constraint: TypeId,
    pub(crate) circular_constraint: TypeId,
    pub(crate) string_number_symbol: TypeId,
    pub(crate) generic: crate::generic::GenericCaches,
    pub(crate) properties: crate::properties::PropertyCaches,
}

impl<'a> Checker<'a> {
    pub fn new(files: Vec<SourceFile<'a>>) -> Self {
        let mut symbols = crate::binder::bind(&files);
        // `globalThisSymbol`: a module whose exports are the globals, itself
        // among them.
        let mut global_this = crate::symbol::Symbol::new(crate::symbol::SymbolFlags::MODULE, "globalThis");
        global_this.check_flags = crate::symbol::CheckFlags::READONLY;
        let global_this = symbols.add(global_this);
        symbols.globals.insert("globalThis".to_string(), global_this);
        symbols.get_mut(global_this).exports = Some(symbols.globals.clone());
        let mut file_by_name = FxHashMap::with_capacity_and_hasher(files.len(), Default::default());
        let mut file_by_path = FxHashMap::with_capacity_and_hasher(files.len(), Default::default());
        for (i, f) in files.iter().enumerate() {
            let id = i as crate::symbol::FileId;
            file_by_name.entry(f.name.clone()).or_insert(id);
            file_by_path.entry(crate::declared::normalize(std::path::Path::new(&f.name))).or_insert(id);
        }
        let placeholder = TypeId(0);
        let mut c = Checker {
            files,
            file_by_name,
            file_by_path,
            module_resolutions: FxHashMap::default(),
            symbols,
            types: Vec::new(),
            signatures: Vec::new(),
            mappers: Vec::new(),
            could_contain: FxHashMap::default(),
            links: FxHashMap::default(),
            diagnostics: Vec::new(),
            resolved: FxHashMap::default(),
            base_types: FxHashMap::default(),
            base_types_partial: FxHashMap::default(),
            base_constructor_types: FxHashMap::default(),
            unresolved_symbols: FxHashMap::default(),
            regular_unions: FxHashMap::default(),
            global_aliases: Vec::new(),
            global_aliases_known: false,
            error_types: FxHashMap::default(),
            created_scopes: FxHashMap::default(),
            resolving: Vec::new(),
            resolution_start: 0,
            resolving_members: Vec::new(),
            node_types: FxHashMap::default(),
            expressions: FxHashMap::default(),
            signature_of: FxHashMap::default(),
            literals: FxHashMap::default(),
            unions: FxHashMap::default(),
            json_cell: None,
            intersections: FxHashMap::default(),
            references: FxHashMap::default(),
            deferred_references: FxHashMap::default(),
            tuple_targets: FxHashMap::default(),
            mapper_ids: FxHashMap::default(),
            active_mappers: Vec::new(),
            active_mapper_caches: Vec::new(),
            instantiation_count: 0,
            signature_instantiations: FxHashMap::default(),
            object_instantiations: FxHashMap::default(),
            instantiation_depth: 0,
            outer_params: FxHashMap::default(),
            relation_caches: crate::relater::RelationCaches::default(),
            regular_literals: FxHashMap::default(),
            widening: crate::widening::WideningCaches::default(),
            enums: crate::enums::EnumCaches::default(),
            inference: crate::inference::InferenceArena::default(),
            markers: [None, None, None],
            anonymous_by_decl: FxHashMap::default(),
            options: Options::default(),
            synthetic_default: rustc_hash::FxHashSet::default(),
            stores_keep_declared: false,
            checked_files: rustc_hash::FxHashSet::default(),
            deferred: Vec::new(),
            deferred_seen: FxHashSet::default(),
            context_checked: FxHashSet::default(),
            computed_names: FxHashMap::default(),
            contextual_infos: Vec::new(),
            inference_context_infos: Vec::new(),
            discriminated_contextual_types: FxHashMap::default(),
            context_free_types: FxHashMap::default(),
            contains_this: FxHashSet::default(),
            this_scanned: FxHashSet::default(),
            isolated_signature_types: FxHashMap::default(),
            any_signature: SignatureId(0),
            unknown_signature: SignatureId(0),
            resolving_signature: SignatureId(0),
            silent_never_signature: SignatureId(0),
            any_function_type: placeholder,
            optional_type: placeholder,
            union_signatures: FxHashMap::default(),
            late_bound: FxHashMap::default(),
            awaited_caches: Default::default(),
            type_parameter_defaults: FxHashMap::default(),
            alias_instantiations: FxHashMap::default(),
            unique_symbols: FxHashMap::default(),
            resolved_symbols: FxHashMap::default(),
            resolved_signatures: FxHashMap::default(),
            chosen_overloads: FxHashMap::default(),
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
            non_inferrable_any: placeholder,
            pattern_for_type: FxHashMap::default(),
            iteration_types_cache: FxHashMap::default(),
            in_check_identifier: rustc_hash::FxHashSet::default(),
            contextual_binding_patterns: Vec::new(),
            silent_never: placeholder,
            implicit_never: placeholder,
            unreachable_never: placeholder,
            wildcard: placeholder,
            no_constraint: placeholder,
            circular_constraint: placeholder,
            string_number_symbol: placeholder,
            generic: crate::generic::GenericCaches::default(),
            properties: crate::properties::PropertyCaches::default(),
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
        c.resolved.insert(c.empty_object, Rc::new(Resolved::default()));
        c.auto_type = c.intrinsic(TypeFlags::ANY, "any");
        c.types[c.auto_type.0 as usize].object_flags = ObjectFlags::NON_INFERRABLE_TYPE;
        c.silent_never = c.intrinsic(TypeFlags::NEVER, "never");
        c.types[c.silent_never.0 as usize].object_flags |= ObjectFlags::NON_INFERRABLE_TYPE;
        c.implicit_never = c.intrinsic(TypeFlags::NEVER, "never");
        c.wildcard = c.intrinsic(TypeFlags::ANY, "any");
        c.non_inferrable_any = c.intrinsic(TypeFlags::ANY, "any");
        c.types[c.non_inferrable_any.0 as usize].object_flags |= ObjectFlags::NON_INFERRABLE_TYPE;
        c.no_constraint = c.add(Type::new(TypeFlags::OBJECT, TypeData::Object(ObjectKind::Anonymous { mapper: None, decl: None, target: None })));
        c.circular_constraint = c.add(Type::new(TypeFlags::OBJECT, TypeData::Object(ObjectKind::Anonymous { mapper: None, decl: None, target: None })));
        c.string_number_symbol = c.get_union_type(&[c.string, c.number, c.es_symbol]);
        c.unreachable_never = c.intrinsic(TypeFlags::NEVER, "never");
        c.any_array_type = c.create_array_type(c.any, false);
        c.auto_array_type = c.create_array_type(c.auto_type, false);
        if c.auto_array_type == c.any_array_type {
            c.auto_array_type = c.add(Type::new(TypeFlags::OBJECT, TypeData::Object(ObjectKind::Anonymous { mapper: None, decl: None, target: None })));
        }
        c.any_signature = c.add_signature(Signature { resolved_return: Some(c.any), ..Signature::default() });
        c.unknown_signature = c.add_signature(Signature { resolved_return: Some(c.error), ..Signature::default() });
        c.resolving_signature = c.add_signature(Signature { resolved_return: Some(c.any), ..Signature::default() });
        c.silent_never_signature = c.add_signature(Signature { resolved_return: Some(c.silent_never), ..Signature::default() });
        c.optional_type = c.intrinsic(TypeFlags::UNDEFINED, "undefined");
        c.any_function_type = c.add(Type::new(TypeFlags::OBJECT, TypeData::Object(ObjectKind::Anonymous { mapper: None, decl: None, target: None })));
        c.types[c.any_function_type.0 as usize].object_flags = ObjectFlags::ANONYMOUS | ObjectFlags::NON_INFERRABLE_TYPE;
        c.resolved.insert(c.any_function_type, Rc::new(Resolved::default()));
        c.merge_export_stars();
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

    /// The target `T` of a deferred index type `keyof T`, if `id` is one.
    pub fn index_target(&self, id: TypeId) -> Option<TypeId> {
        match self.types[id.0 as usize].data {
            TypeData::Index { target } => Some(target),
            _ => None,
        }
    }

    fn intrinsic(&mut self, flags: TypeFlags, name: &'static str) -> TypeId {
        self.add(Type::new(flags, TypeData::Intrinsic { name }))
    }

    pub(crate) fn link_fresh(&mut self, regular: TypeId, fresh: TypeId) {
        for t in [regular, fresh] {
            if let TypeData::Literal { fresh: f, regular: r, .. } | TypeData::ComputedEnum { fresh: f, regular: r } = &mut self.types[t.0 as usize].data {
                *f = Some(fresh);
                *r = Some(regular);
            }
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
        if let Some(start) = self.find_resolution_cycle_start(what) {
            for r in &mut self.resolving[start..] {
                r.1 = false;
            }
            return false;
        }
        self.resolving.push((what, true));
        true
    }

    /// `isErrorType`: the error type, or one an unresolved name gave an
    /// alias.
    pub(crate) fn is_error_type(&self, t: TypeId) -> bool {
        t == self.error || (self.flags(t).intersects(TypeFlags::ANY) && self.ty(t).alias.is_some())
    }

    /// `popTypeResolution`: false where the resolution met itself, so what
    /// it computed rests on a placeholder.
    pub(crate) fn pop_resolution(&mut self) -> bool {
        self.resolving.pop().is_none_or(|(_, ok)| ok)
    }

    /// `findResolutionCycleStartIndex`. A resolution whose answer is already
    /// known ends the search, since nothing above it can be a cycle.
    pub(crate) fn find_resolution_cycle_start(&self, what: Resolving) -> Option<usize> {
        for i in (self.resolution_start..self.resolving.len()).rev() {
            let r = self.resolving[i].0;
            if self.resolution_has_property(r) {
                return None;
            }
            if r == what {
                return Some(i);
            }
        }
        None
    }

    /// `typeResolutionHasProperty`.
    fn resolution_has_property(&self, r: Resolving) -> bool {
        match r {
            Resolving::Type(s) => self.links.get(&s).is_some_and(|l| l.ty.is_some()),
            Resolving::Declared(s) => self.links.get(&s).is_some_and(|l| l.declared.is_some()),
            Resolving::Return(s) => self.signature(s).resolved_return.is_some(),
            Resolving::BaseTypes(t) => self.base_types.contains_key(&t),
            Resolving::BaseConstructor(t) => self.base_constructor_types.contains_key(&t),
            Resolving::TypeArguments(t) => self.resolved_type_arguments(t).is_some(),
        }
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
            TypeData::Literal { fresh: Some(f), .. } | TypeData::ComputedEnum { fresh: Some(f), .. } => *f,
            _ => t,
        }
    }

    pub fn get_regular_type(&self, t: TypeId) -> TypeId {
        match &self.ty(t).data {
            TypeData::Literal { regular: Some(r), .. } | TypeData::ComputedEnum { regular: Some(r), .. } => *r,
            _ => t,
        }
    }

    /// `getRegularTypeOfLiteralType`, which for a union is the union of its
    /// members' regular types.
    pub(crate) fn get_regular_type_of_literal_type(&mut self, t: TypeId) -> TypeId {
        if !self.flags(t).intersects(TypeFlags::UNION) {
            return self.get_regular_type(t);
        }
        if let Some(r) = self.regular_unions.get(&t) {
            return *r;
        }
        let r = self.map_type(t, |c, x| c.get_regular_type(x));
        self.regular_unions.insert(t, r);
        r
    }

    pub fn is_fresh_literal(&self, t: TypeId) -> bool {
        matches!(&self.ty(t).data, TypeData::Literal { fresh: Some(f), .. } | TypeData::ComputedEnum { fresh: Some(f), .. } if *f == t)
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
        let mut origin = origin;
        if origin.is_none() && includes.intersects(TypeFlags::UNION) {
            let mut named = Vec::new();
            self.add_named_unions(&mut named, types);
            let reduced: Vec<TypeId> = set
                .iter()
                .copied()
                .filter(|t| !named.iter().any(|u| self.sorted_types_contains(self.ty(*u).types(), *t)))
                .collect();
            if alias.is_none() && named.len() == 1 && reduced.is_empty() {
                return named[0];
            }
            // A denormalized origin is kept only where the union was made
            // from named unions that do not overlap.
            let named_count: usize = named.iter().map(|u| self.ty(*u).types().len()).sum();
            if named_count + reduced.len() == set.len() {
                let mut listed = reduced;
                for u in named {
                    if let Err(i) = listed.binary_search_by(|x| self.compare_types(*x, u)) {
                        listed.insert(i, u);
                    }
                }
                let mut t = Type::new(TypeFlags::UNION, TypeData::Union { types: listed, origin: None });
                t.object_flags = ObjectFlags::NONE;
                origin = Some(self.add(t));
            }
        }
        let mut object_flags = if includes.intersects(TypeFlags::NOT_PRIMITIVE_UNION) { ObjectFlags::NONE } else { ObjectFlags::PRIMITIVE_UNION };
        if includes.intersects(TypeFlags::INTERSECTION) {
            object_flags |= ObjectFlags::CONTAINS_INTERSECTIONS;
        }
        self.get_union_type_from_sorted_list(set, object_flags, alias, origin)
    }

    /// `addNamedUnions`: the unions among `types` that carry a name, an
    /// alias or an origin that is not itself a union, looking through the
    /// constituents of an origin that is.
    fn add_named_unions(&self, named: &mut Vec<TypeId>, types: &[TypeId]) {
        for &t in types {
            let ty = self.ty(t);
            if let TypeData::Union { origin, .. } = &ty.data {
                if ty.alias.is_some() || origin.is_some_and(|o| !self.flags(o).intersects(TypeFlags::UNION)) {
                    if !named.contains(&t) {
                        named.push(t);
                    }
                } else if let Some(o) = origin {
                    let members = self.ty(*o).types().to_vec();
                    self.add_named_unions(named, &members);
                }
            }
        }
    }

    pub(crate) fn get_union_type_from_sorted_list(&mut self, types: Vec<TypeId>, object_flags: ObjectFlags, alias: Option<Alias>, origin: Option<TypeId>) -> TypeId {
        match types.as_slice() {
            [] => return self.never,
            [one] => return *one,
            _ => {}
        }
        let key = match origin {
            None => (types.clone(), OriginKey::None, alias.clone()),
            Some(o) if self.flags(o).intersects(TypeFlags::UNION) => (self.ty(o).types().to_vec(), OriginKey::Union, alias.clone()),
            Some(o) if self.flags(o).intersects(TypeFlags::INTERSECTION) => (self.ty(o).types().to_vec(), OriginKey::Intersection, alias.clone()),
            Some(o) => (Vec::new(), OriginKey::Other(o, types.clone()), alias.clone()),
        };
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

    /// Recursive JSON cell union (`string | number | boolean | null | Json[] | { [key: string]: Json }`).
    /// Cached directly on `Checker` and intentionally not inserted into `self.unions`
    /// so it never aliases a non-recursive union of similar constituents.
    pub fn json_cell_type(&mut self) -> TypeId {
        if let Some(id) = self.json_cell {
            return id;
        }
        let u = self.add(Type::new(
            TypeFlags::UNION,
            TypeData::Union { types: Vec::new(), origin: None },
        ));
        self.json_cell = Some(u);
        let arr = self.array_of(u);
        let rec = self.string_record_of(u);
        let (members, _) = self.add_types_to_union(&[
            self.string,
            self.number,
            self.boolean,
            self.null,
            arr,
            rec,
        ]);
        let propagated = self.propagating_flags(&members);
        let ty = &mut self.types[u.0 as usize];
        ty.data = TypeData::Union { types: members, origin: None };
        ty.object_flags |= propagated;
        u
    }

    pub fn is_json_cell_type(&self, t: TypeId) -> bool {
        self.json_cell == Some(t)
    }

    pub fn is_definitely_present(&mut self, t: TypeId) -> bool {
        self.get_type_with_facts(t, crate::facts::TypeFacts::NE_UNDEFINED_OR_NULL) == t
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

    pub(crate) fn sorted_types_contains(&self, types: &[TypeId], target: TypeId) -> bool {
        if types.len() <= 12 {
            types.contains(&target)
        } else {
            types.binary_search_by(|x| self.compare_types(*x, target)).is_ok()
        }
    }

    fn remove_redundant_literal_types(&self, types: &mut Vec<TypeId>, includes: TypeFlags, reduce_void_undefined: bool) {
        let has_fresh = types.iter().any(|&t| self.is_fresh_literal(t));
        let all = if has_fresh { Some(types.clone()) } else { None };
        types.retain(|&t| {
            let flags = self.flags(t);
            let remove = (flags.intersects(TypeFlags::STRING_LITERAL | TypeFlags::TEMPLATE_LITERAL | TypeFlags::STRING_MAPPING)
                && includes.intersects(TypeFlags::STRING))
                || (flags.intersects(TypeFlags::NUMBER_LITERAL) && includes.intersects(TypeFlags::NUMBER))
                || (flags.intersects(TypeFlags::BIG_INT_LITERAL) && includes.intersects(TypeFlags::BIG_INT))
                || (flags.intersects(TypeFlags::UNIQUE_ES_SYMBOL) && includes.intersects(TypeFlags::ES_SYMBOL))
                || (reduce_void_undefined && flags.intersects(TypeFlags::UNDEFINED) && includes.intersects(TypeFlags::VOID))
                || (has_fresh
                    && self.is_fresh_literal(t)
                    && all.as_deref().is_some_and(|a| self.sorted_types_contains(a, self.get_regular_type(t))));
            !remove
        });
    }

    /// `removeSubtypes`: every constituent a strict subtype of another goes.
    fn remove_subtypes(&mut self, types: Vec<TypeId>) -> Vec<TypeId> {
        // Fast path: after `remove_redundant_literal_types`, if every member is
        // a distinct non-enum unit/primitive literal (and no base primitive or
        // object/instantiable type is present), no member can be a strict
        // subtype of another.
        let mut kept = types;
        let has_non_unit_or_enum = kept.iter().any(|&t| {
            let f = self.flags(t);
            !f.intersects(TypeFlags::UNIT) || f.intersects(TypeFlags::ENUM_LITERAL)
        });
        if !has_non_unit_or_enum {
            return kept;
        }
        let mut i = kept.len();
        while i > 0 {
            i -= 1;
            let source = kept[i];
            let sf = self.flags(source);
            let source_plain_unit = sf.intersects(TypeFlags::UNIT) && !sf.intersects(TypeFlags::ENUM_LITERAL);
            let removable = kept.iter().any(|&target| {
                if target == source {
                    return false;
                }
                if source_plain_unit {
                    let tf = self.flags(target);
                    if tf.intersects(TypeFlags::UNIT) && !tf.intersects(TypeFlags::ENUM_LITERAL) {
                        return false;
                    }
                }
                self.is_type_strict_subtype_of(source, target)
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
        self.get_intersection_type_ex(types, false, alias)
    }

    /// `getIntersectionTypeEx`, with `IntersectionFlagsNoConstraintReduction`
    /// as the one flag a caller sets.
    pub(crate) fn get_intersection_type_ex(&mut self, types: &[TypeId], no_constraint_reduction: bool, alias: Option<Alias>) -> TypeId {
        let mut set: Vec<TypeId> = Vec::with_capacity(types.len());
        let includes = self.add_types_to_intersection(&mut set, TypeFlags::NONE, types);
        if includes.intersects(TypeFlags::NEVER) {
            return if set.contains(&self.silent_never) { self.silent_never } else { self.never };
        }
        let disjoint = TypeFlags::NON_PRIMITIVE
            | TypeFlags::STRING_LIKE
            | TypeFlags::NUMBER_LIKE
            | TypeFlags::BIG_INT_LIKE
            | TypeFlags::BOOLEAN_LIKE
            | TypeFlags::ES_SYMBOL_LIKE
            | TypeFlags::VOID_LIKE
            | TypeFlags::NULL;
        let excludes = |d: TypeFlags| includes.intersects(d) && includes.intersects(disjoint.without(d));
        if (includes.intersects(TypeFlags::NULLABLE) && includes.intersects(TypeFlags::OBJECT | TypeFlags::NON_PRIMITIVE | TypeFlags::INCLUDES_EMPTY_OBJECT))
            || excludes(TypeFlags::NON_PRIMITIVE)
            || excludes(TypeFlags::STRING_LIKE)
            || excludes(TypeFlags::NUMBER_LIKE)
            || excludes(TypeFlags::BIG_INT_LIKE)
            || excludes(TypeFlags::ES_SYMBOL_LIKE)
            || excludes(TypeFlags::VOID_LIKE)
        {
            return self.never;
        }
        if includes.intersects(TypeFlags::TEMPLATE_LITERAL | TypeFlags::STRING_MAPPING) && includes.intersects(TypeFlags::STRING_LITERAL) && self.extract_redundant_template_literals(&mut set) {
            return self.never;
        }
        if includes.intersects(TypeFlags::ANY) {
            return if includes.intersects(TypeFlags::INCLUDES_WILDCARD) {
                self.wildcard
            } else if includes.intersects(TypeFlags::INCLUDES_ERROR) {
                self.error
            } else {
                self.any
            };
        }
        if (includes.intersects(TypeFlags::STRING) && includes.intersects(TypeFlags::STRING_LITERAL | TypeFlags::TEMPLATE_LITERAL | TypeFlags::STRING_MAPPING))
            || (includes.intersects(TypeFlags::NUMBER) && includes.intersects(TypeFlags::NUMBER_LITERAL))
            || (includes.intersects(TypeFlags::BIG_INT) && includes.intersects(TypeFlags::BIG_INT_LITERAL))
            || (includes.intersects(TypeFlags::ES_SYMBOL) && includes.intersects(TypeFlags::UNIQUE_ES_SYMBOL))
            || (includes.intersects(TypeFlags::VOID) && includes.intersects(TypeFlags::UNDEFINED))
            || (includes.intersects(TypeFlags::INCLUDES_EMPTY_OBJECT) && includes.intersects(TypeFlags::DEFINITELY_NON_NULLABLE))
        {
            self.remove_redundant_supertypes(&mut set, includes);
        }
        if set.is_empty() {
            return self.unknown;
        }
        if set.len() == 1 {
            return set[0];
        }
        if set.len() == 2 && !no_constraint_reduction {
            let var_index = if self.flags(set[0]).intersects(TypeFlags::TYPE_VARIABLE) { 0 } else { 1 };
            let (variable, primitive) = (set[var_index], set[1 - var_index]);
            let pf = self.flags(primitive);
            if self.flags(variable).intersects(TypeFlags::TYPE_VARIABLE)
                && ((pf.intersects(TypeFlags::PRIMITIVE | TypeFlags::NON_PRIMITIVE) && !self.is_generic_string_like_type(primitive))
                    || includes.intersects(TypeFlags::INCLUDES_EMPTY_OBJECT))
                && let Some(constraint) = self.base_constraint_of_type(variable)
                && self.every_type(constraint, |c, x| c.flags(x).intersects(TypeFlags::PRIMITIVE | TypeFlags::NON_PRIMITIVE) || c.is_empty_anonymous_object_type(x))
            {
                if self.is_type_strict_subtype_of(constraint, primitive) {
                    return variable;
                }
                let some_sub = self.flags(constraint).intersects(TypeFlags::UNION) && self.some_type(constraint, |c, n| c.is_type_strict_subtype_of(n, primitive));
                if !some_sub && !self.is_type_strict_subtype_of(primitive, constraint) {
                    return self.never;
                }
            }
        }
        let key = (set.clone(), alias.clone());
        if let Some(id) = self.intersections.get(&key) {
            return *id;
        }
        let result = if includes.intersects(TypeFlags::UNION) {
            if self.intersect_unions_of_primitive_types(&mut set) {
                self.get_intersection_type_ex(&set, no_constraint_reduction, alias)
            } else if set.iter().all(|t| self.is_union_with(*t, TypeFlags::UNDEFINED, 1)) {
                let filtered: Vec<TypeId> = set.iter().map(|t| self.filter_type(*t, |c, x| !c.flags(x).intersects(TypeFlags::UNDEFINED))).collect();
                let i = self.get_intersection_type_ex(&filtered, no_constraint_reduction, None);
                self.get_union_type_ex(&[i, self.undefined], UnionReduction::Literal, alias, None)
            } else if set.iter().all(|t| self.is_union_with(*t, TypeFlags::NULL, 2)) {
                let filtered: Vec<TypeId> = set.iter().map(|t| self.filter_type(*t, |c, x| !c.flags(x).intersects(TypeFlags::NULL))).collect();
                let i = self.get_intersection_type_ex(&filtered, no_constraint_reduction, None);
                self.get_union_type_ex(&[i, self.null], UnionReduction::Literal, alias, None)
            } else if set.len() >= 3 && types.len() > 2 {
                let middle = set.len() / 2;
                let a = self.get_intersection_type_ex(&set[..middle], no_constraint_reduction, None);
                let b = self.get_intersection_type_ex(&set[middle..], no_constraint_reduction, None);
                self.get_intersection_type_ex(&[a, b], no_constraint_reduction, alias)
            } else {
                if self.cross_product_union_size(&set) >= 100_000 {
                    return self.error;
                }
                let constituents = self.cross_product_intersections(&set, no_constraint_reduction);
                let origin = if constituents.iter().any(|t| self.flags(*t).intersects(TypeFlags::INTERSECTION))
                    && self.constituent_count_of_types(&constituents) > self.constituent_count_of_types(&set)
                {
                    let mut ty = Type::new(TypeFlags::INTERSECTION, TypeData::Intersection { types: set.clone() });
                    ty.object_flags = self.propagating_flags(&set);
                    Some(self.add(ty))
                } else {
                    None
                };
                self.get_union_type_ex(&constituents, UnionReduction::Literal, alias, origin)
            }
        } else {
            let propagated = self.propagating_flags(types);
            let mut t = Type::new(TypeFlags::INTERSECTION, TypeData::Intersection { types: set });
            t.object_flags = propagated;
            t.alias = alias;
            self.add(t)
        };
        self.intersections.insert(key, result);
        result
    }

    /// `addTypesToIntersection`: flattened, regular literals, `{}` once,
    /// two distinct units reduced to `never`.
    fn add_types_to_intersection(&mut self, set: &mut Vec<TypeId>, includes: TypeFlags, types: &[TypeId]) -> TypeFlags {
        let mut includes = includes;
        for &t in types {
            let t = self.get_regular_type(t);
            let flags = self.flags(t);
            if flags.intersects(TypeFlags::INTERSECTION) {
                let members = self.ty(t).types().to_vec();
                includes = self.add_types_to_intersection(set, includes, &members);
                continue;
            }
            if self.is_empty_anonymous_object_type(t) {
                if !includes.intersects(TypeFlags::INCLUDES_EMPTY_OBJECT) {
                    includes |= TypeFlags::INCLUDES_EMPTY_OBJECT;
                    set.push(t);
                }
                continue;
            }
            if flags.intersects(TypeFlags::ANY_OR_UNKNOWN) {
                if t == self.wildcard {
                    includes |= TypeFlags::INCLUDES_WILDCARD;
                }
                if t == self.error {
                    includes |= TypeFlags::INCLUDES_ERROR;
                }
            } else if !set.contains(&t) {
                if flags.intersects(TypeFlags::UNIT) && includes.intersects(TypeFlags::UNIT) {
                    includes |= TypeFlags::NON_PRIMITIVE;
                }
                set.push(t);
            }
            includes |= flags & TypeFlags::INCLUDES_MASK;
        }
        includes
    }

    fn remove_redundant_supertypes(&mut self, set: &mut Vec<TypeId>, includes: TypeFlags) {
        let mut i = set.len();
        while i > 0 {
            i -= 1;
            let t = set[i];
            let f = self.flags(t);
            let remove = (f.intersects(TypeFlags::STRING) && includes.intersects(TypeFlags::STRING_LITERAL | TypeFlags::TEMPLATE_LITERAL | TypeFlags::STRING_MAPPING))
                || (f.intersects(TypeFlags::NUMBER) && includes.intersects(TypeFlags::NUMBER_LITERAL))
                || (f.intersects(TypeFlags::BIG_INT) && includes.intersects(TypeFlags::BIG_INT_LITERAL))
                || (f.intersects(TypeFlags::ES_SYMBOL) && includes.intersects(TypeFlags::UNIQUE_ES_SYMBOL))
                || (f.intersects(TypeFlags::VOID) && includes.intersects(TypeFlags::UNDEFINED))
                || (self.is_empty_anonymous_object_type(t) && includes.intersects(TypeFlags::DEFINITELY_NON_NULLABLE));
            if remove {
                set.remove(i);
            }
        }
    }

    /// `extractRedundantTemplateLiterals`: true where the intersection of
    /// the literals and the patterns is empty.
    fn extract_redundant_template_literals(&mut self, set: &mut Vec<TypeId>) -> bool {
        let literals: Vec<TypeId> = set.iter().copied().filter(|t| self.flags(*t).intersects(TypeFlags::STRING_LITERAL)).collect();
        let mut i = set.len();
        while i > 0 {
            i -= 1;
            let t = set[i];
            if !self.flags(t).intersects(TypeFlags::TEMPLATE_LITERAL | TypeFlags::STRING_MAPPING) {
                continue;
            }
            for &l in &literals {
                if self.is_type_subtype_of(l, t) {
                    set.remove(i);
                    break;
                }
                if self.is_pattern_literal_type(t) {
                    return true;
                }
            }
        }
        false
    }

    /// `intersectUnionsOfPrimitiveTypes`.
    fn intersect_unions_of_primitive_types(&mut self, set: &mut Vec<TypeId>) -> bool {
        let Some(index) = set.iter().position(|t| self.object_flags(*t).intersects(ObjectFlags::PRIMITIVE_UNION)) else { return false };
        let mut unions = vec![set[index]];
        let mut i = index + 1;
        while i < set.len() {
            if self.object_flags(set[i]).intersects(ObjectFlags::PRIMITIVE_UNION) {
                unions.push(set.remove(i));
            } else {
                i += 1;
            }
        }
        if unions.len() == 1 {
            return false;
        }
        let mut checked = Vec::new();
        let mut result: Vec<TypeId> = Vec::new();
        for &u in &unions {
            for t in self.ty(u).types().to_vec() {
                if checked.contains(&t) {
                    continue;
                }
                checked.push(t);
                if unions.iter().all(|u| self.primitive_union_contains(*u, t)) && !result.contains(&t) {
                    result.push(t);
                }
            }
        }
        result.sort_by(|a, b| self.compare_types(*a, *b));
        set[index] = self.get_union_type_from_sorted_list(result, ObjectFlags::PRIMITIVE_UNION, None, None);
        true
    }

    /// `unionContainsType` with `matchSymbol`.
    fn primitive_union_contains(&self, union: TypeId, t: TypeId) -> bool {
        let types = self.ty(union).types();
        if types.contains(&t) {
            return true;
        }
        let f = self.flags(t);
        let primitive = if f.intersects(TypeFlags::STRING_LITERAL) {
            Some(self.string)
        } else if f.intersects(TypeFlags::ENUM | TypeFlags::NUMBER_LITERAL) {
            Some(self.number)
        } else if f.intersects(TypeFlags::BIG_INT_LITERAL) {
            Some(self.bigint)
        } else if f.intersects(TypeFlags::UNIQUE_ES_SYMBOL) {
            Some(self.es_symbol)
        } else {
            None
        };
        primitive.is_some_and(|p| types.contains(&p))
    }

    fn is_union_with(&self, t: TypeId, kind: TypeFlags, within: usize) -> bool {
        self.flags(t).intersects(TypeFlags::UNION) && self.ty(t).types().iter().take(within).any(|m| self.flags(*m).intersects(kind))
    }

    fn cross_product_union_size(&self, types: &[TypeId]) -> usize {
        let mut size: usize = 1;
        for t in types {
            if self.flags(*t).intersects(TypeFlags::UNION) {
                size = size.saturating_mul(self.ty(*t).types().len());
            } else if self.flags(*t).intersects(TypeFlags::NEVER) {
                return 0;
            }
        }
        size
    }

    fn cross_product_intersections(&mut self, types: &[TypeId], no_constraint_reduction: bool) -> Vec<TypeId> {
        let count = self.cross_product_union_size(types);
        let mut out = Vec::new();
        for i in 0..count {
            let mut constituents = types.to_vec();
            let mut n = i;
            for j in (0..types.len()).rev() {
                if self.flags(types[j]).intersects(TypeFlags::UNION) {
                    let members = self.ty(types[j]).types();
                    constituents[j] = members[n % members.len()];
                    n /= members.len();
                }
            }
            let t = self.get_intersection_type_ex(&constituents, no_constraint_reduction, None);
            if !self.flags(t).intersects(TypeFlags::NEVER) {
                out.push(t);
            }
        }
        out
    }

    fn constituent_count(&self, t: TypeId) -> usize {
        let ty = self.ty(t);
        if !ty.flags.intersects(TypeFlags::UNION_OR_INTERSECTION) || ty.alias.is_some() {
            return 1;
        }
        if let TypeData::Union { origin: Some(o), .. } = ty.data {
            return self.constituent_count(o);
        }
        self.constituent_count_of_types(ty.types())
    }

    fn constituent_count_of_types(&self, types: &[TypeId]) -> usize {
        types.iter().map(|t| self.constituent_count(*t)).sum()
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
                    (
                        ObjectKind::Reference { target: x, node: n1, mapper: m1, resolved_type_arguments: xa },
                        ObjectKind::Reference { target: y, node: n2, mapper: m2, resolved_type_arguments: ya },
                    ) => {
                        let c = self.compare_tuple_targets(*x, *y);
                        if c != Ordering::Equal {
                            c
                        } else if let (None, None, Some(xa), Some(ya)) = (n1, n2, xa, ya) {
                            self.compare_type_lists(xa, ya)
                        } else {
                            // A deferred reference is ordered by where it is
                            // written and then by what it was instantiated
                            // with, never by arguments it may not have read.
                            self.compare_nodes(*n1, *n2).then_with(|| self.compare_type_mappers(*m1, *m2))
                        }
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
            (TypeData::IndexedAccess { object: o1, index: i1, .. }, TypeData::IndexedAccess { object: o2, index: i2, .. }) => {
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

    /// `compareNodes`: by file and then by position, one that is missing
    /// last.
    fn compare_nodes(&self, a: Option<Decl>, b: Option<Decl>) -> Ordering {
        match (a, b) {
            (a, b) if a == b => Ordering::Equal,
            (None, _) => Ordering::Greater,
            (_, None) => Ordering::Less,
            (Some(a), Some(b)) => a.file.cmp(&b.file).then_with(|| self.node_start(a).cmp(&self.node_start(b))),
        }
    }

    /// `compareTypeMappers`.
    fn compare_type_mappers(&self, a: Option<MapperId>, b: Option<MapperId>) -> Ordering {
        let kind = |m: &Mapper| match m {
            Mapper::Array { sources, .. } if sources.len() == 1 => 1,
            Mapper::Array { .. } => 2,
            Mapper::Merged(..) => 3,
            _ => 0,
        };
        match (a, b) {
            (a, b) if a == b => Ordering::Equal,
            (None, _) => Ordering::Greater,
            (_, None) => Ordering::Less,
            (Some(a), Some(b)) => {
                let (m1, m2) = (&self.mappers[a.0 as usize], &self.mappers[b.0 as usize]);
                kind(m1).cmp(&kind(m2)).then_with(|| match (m1, m2) {
                    (Mapper::Array { sources: s1, targets: t1 }, Mapper::Array { sources: s2, targets: t2 }) => {
                        self.compare_type_lists(s1, s2).then_with(|| self.compare_type_lists(t1, t2))
                    }
                    (Mapper::Merged(a1, a2), Mapper::Merged(b1, b2)) => {
                        self.compare_type_mappers(Some(*a1), Some(*b1)).then_with(|| self.compare_type_mappers(Some(*a2), Some(*b2)))
                    }
                    _ => Ordering::Equal,
                })
            }
        }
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
                match (s1.declarations.first(), s2.declarations.first()) {
                    (Some(d1), Some(d2)) => {
                        let c = d1.file.cmp(&d2.file).then_with(|| self.node_start(*d1).cmp(&self.node_start(*d2)));
                        if c != Ordering::Equal {
                            return c;
                        }
                    }
                    (Some(_), None) => return Ordering::Less,
                    (None, Some(_)) => return Ordering::Greater,
                    (None, None) => {}
                }
                s1.name.cmp(&s2.name).then_with(|| a.0.cmp(&b.0))
            }
        }
    }

    pub(crate) fn node_start(&self, d: Decl) -> u32 {
        use oxc_span::GetSpan;
        self.files[d.file as usize].sem().nodes().kind(d.node).span().start
    }
}
