//! `types.go`: what a type is. Every type lives in one arena and is named by
//! its index; the constructors that intern (`getUnionType`, the literal
//! types, references to a generic target) hand back the one that exists.

use crate::flags::flags;
use crate::symbol::SymbolId;

flags! {
    TypeFlags: u32 {
        NONE = 0;
        ANY = 1 << 0;
        UNKNOWN = 1 << 1;
        UNDEFINED = 1 << 2;
        NULL = 1 << 3;
        VOID = 1 << 4;
        STRING = 1 << 5;
        NUMBER = 1 << 6;
        BIG_INT = 1 << 7;
        BOOLEAN = 1 << 8;
        ES_SYMBOL = 1 << 9;
        STRING_LITERAL = 1 << 10;
        NUMBER_LITERAL = 1 << 11;
        BIG_INT_LITERAL = 1 << 12;
        BOOLEAN_LITERAL = 1 << 13;
        UNIQUE_ES_SYMBOL = 1 << 14;
        ENUM_LITERAL = 1 << 15;
        ENUM = 1 << 16;
        NON_PRIMITIVE = 1 << 17;
        NEVER = 1 << 18;
        TYPE_PARAMETER = 1 << 19;
        OBJECT = 1 << 20;
        INDEX = 1 << 21;
        TEMPLATE_LITERAL = 1 << 22;
        STRING_MAPPING = 1 << 23;
        SUBSTITUTION = 1 << 24;
        INDEXED_ACCESS = 1 << 25;
        CONDITIONAL = 1 << 26;
        UNION = 1 << 27;
        INTERSECTION = 1 << 28;
        RESERVED1 = 1 << 29;
        RESERVED2 = 1 << 30;

        ANY_OR_UNKNOWN = (1 << 0) | (1 << 1);
        NULLABLE = (1 << 2) | (1 << 3);
        LITERAL = (1 << 10) | (1 << 11) | (1 << 12) | (1 << 13);
        UNIT = (1 << 16) | (1 << 10) | (1 << 11) | (1 << 12) | (1 << 13) | (1 << 14) | (1 << 2) | (1 << 3);
        FRESHABLE = (1 << 16) | (1 << 10) | (1 << 11) | (1 << 12) | (1 << 13);
        STRING_OR_NUMBER_LITERAL = (1 << 10) | (1 << 11);
        DEFINITELY_FALSY = (1 << 10) | (1 << 11) | (1 << 12) | (1 << 13) | (1 << 4) | (1 << 2) | (1 << 3);
        POSSIBLY_FALSY = (1 << 10) | (1 << 11) | (1 << 12) | (1 << 13) | (1 << 4) | (1 << 2) | (1 << 3)
            | (1 << 5) | (1 << 6) | (1 << 7) | (1 << 8);
        INTRINSIC = (1 << 0) | (1 << 1) | (1 << 5) | (1 << 6) | (1 << 7) | (1 << 9) | (1 << 4) | (1 << 2)
            | (1 << 3) | (1 << 18) | (1 << 17);
        STRING_LIKE = (1 << 5) | (1 << 10) | (1 << 22) | (1 << 23);
        NUMBER_LIKE = (1 << 6) | (1 << 11) | (1 << 16);
        BIG_INT_LIKE = (1 << 7) | (1 << 12);
        BOOLEAN_LIKE = (1 << 8) | (1 << 13);
        ENUM_LIKE = (1 << 16) | (1 << 15);
        ES_SYMBOL_LIKE = (1 << 9) | (1 << 14);
        VOID_LIKE = (1 << 4) | (1 << 2);
        PRIMITIVE = (1 << 5) | (1 << 10) | (1 << 22) | (1 << 23) | (1 << 6) | (1 << 11) | (1 << 16)
            | (1 << 7) | (1 << 12) | (1 << 8) | (1 << 13) | (1 << 15) | (1 << 9) | (1 << 14) | (1 << 4)
            | (1 << 2) | (1 << 3);
        DEFINITELY_NON_NULLABLE = (1 << 5) | (1 << 10) | (1 << 22) | (1 << 23) | (1 << 6) | (1 << 11)
            | (1 << 16) | (1 << 7) | (1 << 12) | (1 << 8) | (1 << 13) | (1 << 15) | (1 << 9) | (1 << 14)
            | (1 << 20) | (1 << 17);
        UNION_OR_INTERSECTION = (1 << 27) | (1 << 28);
        STRUCTURED_TYPE = (1 << 20) | (1 << 27) | (1 << 28);
        TYPE_VARIABLE = (1 << 19) | (1 << 25);
        INSTANTIABLE_NON_PRIMITIVE = (1 << 19) | (1 << 25) | (1 << 26) | (1 << 24);
        INSTANTIABLE_PRIMITIVE = (1 << 21) | (1 << 22) | (1 << 23);
        INSTANTIABLE = (1 << 19) | (1 << 25) | (1 << 26) | (1 << 24) | (1 << 21) | (1 << 22) | (1 << 23);
        STRUCTURED_OR_INSTANTIABLE = (1 << 20) | (1 << 27) | (1 << 28) | (1 << 19) | (1 << 25) | (1 << 26)
            | (1 << 24) | (1 << 21) | (1 << 22) | (1 << 23);
        INCLUDES_MASK = (1 << 0) | (1 << 1) | (1 << 5) | (1 << 10) | (1 << 22) | (1 << 23) | (1 << 6)
            | (1 << 11) | (1 << 16) | (1 << 7) | (1 << 12) | (1 << 8) | (1 << 13) | (1 << 15) | (1 << 9)
            | (1 << 14) | (1 << 4) | (1 << 2) | (1 << 3) | (1 << 18) | (1 << 20) | (1 << 27) | (1 << 28)
            | (1 << 17);
        INCLUDES_MISSING_TYPE = 1 << 19;
        INCLUDES_NON_WIDENING_TYPE = 1 << 21;
        INCLUDES_WILDCARD = 1 << 25;
        INCLUDES_EMPTY_OBJECT = 1 << 26;
        INCLUDES_INSTANTIABLE = 1 << 24;
        INCLUDES_ERROR = 1 << 30;
        SINGLETON = (1 << 0) | (1 << 1) | (1 << 5) | (1 << 6) | (1 << 8) | (1 << 7) | (1 << 9) | (1 << 4) | (1 << 2) | (1 << 3) | (1 << 18) | (1 << 17);
        DISJOINT_DOMAINS = (1 << 17) | (1 << 5) | (1 << 10) | (1 << 22) | (1 << 23) | (1 << 6) | (1 << 11) | (1 << 16) | (1 << 7) | (1 << 12)
            | (1 << 8) | (1 << 13) | (1 << 9) | (1 << 14) | (1 << 4) | (1 << 2) | (1 << 3);
        SIMPLIFIABLE = (1 << 25) | (1 << 26) | (1 << 21);
        NOT_PRIMITIVE_UNION = (1 << 0) | (1 << 1) | (1 << 4) | (1 << 18) | (1 << 20) | (1 << 28) | (1 << 24);
    }
}

flags! {
    ObjectFlags: u32 {
        NONE = 0;
        CLASS = 1 << 0;
        INTERFACE = 1 << 1;
        REFERENCE = 1 << 2;
        TUPLE = 1 << 3;
        ANONYMOUS = 1 << 4;
        MAPPED = 1 << 5;
        INSTANTIATED = 1 << 6;
        OBJECT_LITERAL = 1 << 7;
        EVOLVING_ARRAY = 1 << 8;
        OBJECT_LITERAL_PATTERN_WITH_COMPUTED_PROPERTIES = 1 << 9;
        REVERSE_MAPPED = 1 << 10;
        JS_LITERAL = 1 << 12;
        FRESH_LITERAL = 1 << 13;
        ARRAY_LITERAL = 1 << 14;
        PRIMITIVE_UNION = 1 << 15;
        CONTAINS_WIDENING_TYPE = 1 << 16;
        CONTAINS_OBJECT_OR_ARRAY_LITERAL = 1 << 17;
        NON_INFERRABLE_TYPE = 1 << 18;
        MEMBERS_RESOLVED = 1 << 21;
        OBJECT_REST_TYPE = 1 << 23;
        CONTAINS_INTERSECTIONS = 1 << 25;
        CONTAINS_SPREAD = 1 << 26;

        CLASS_OR_INTERFACE = (1 << 0) | (1 << 1);
        REQUIRES_WIDENING = (1 << 16) | (1 << 17);
        PROPAGATING_FLAGS = (1 << 16) | (1 << 17) | (1 << 18);
        OBJECT_TYPE_KIND_MASK = (1 << 0) | (1 << 1) | (1 << 2) | (1 << 3) | (1 << 4) | (1 << 5) | (1 << 10) | (1 << 8);
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub struct TypeId(pub u32);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub struct SignatureId(pub u32);

/// A literal type's value. A number is held by its bits so the value is
/// `Eq`; `-0` and `0` are one literal type, as `tsc` normalises them.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Literal {
    Str(String),
    Num(u64),
    BigInt(String),
    Bool(bool),
}

impl Literal {
    pub fn num(v: f64) -> Self {
        Literal::Num(if v == 0.0 { 0f64.to_bits() } else { v.to_bits() })
    }

    pub fn as_num(&self) -> Option<f64> {
        match self {
            Literal::Num(bits) => Some(f64::from_bits(*bits)),
            _ => None,
        }
    }
}

flags! {
    /// `ElementFlags` of a tuple's positions.
    ElementFlags: u32 {
        NONE = 0;
        REQUIRED = 1 << 0;
        OPTIONAL = 1 << 1;
        REST = 1 << 2;
        VARIADIC = 1 << 3;
        FIXED = (1 << 0) | (1 << 1);
        VARIABLE = (1 << 2) | (1 << 3);
        NON_REQUIRED = (1 << 1) | (1 << 2) | (1 << 3);
    }
}

#[derive(Clone, Debug)]
pub enum ObjectKind {
    /// A class or an interface. A generic one is also the target its
    /// references instantiate, its own type parameters standing in for the
    /// arguments (`InterfaceType` with `TypeReference` in the Go source).
    Interface {
        type_parameters: Vec<TypeId>,
        outer_type_parameters: Vec<TypeId>,
        local_type_parameters: Vec<TypeId>,
        this_type: Option<TypeId>,
    },
    /// The generic target of tuple types of one shape.
    TupleTarget {
        element_flags: Vec<ElementFlags>,
        min_length: usize,
        fixed_length: usize,
        readonly: bool,
        type_parameters: Vec<TypeId>,
        labels: Vec<Option<String>>,
    },
    /// `Array<string>`, `[number, string]`: a target and its arguments
    /// (`TypeReference`). A deferred one holds the node it was written at and
    /// no arguments until `getTypeArguments` reads them from it, through the
    /// mapper where it is an instantiation, which is what lets an alias name
    /// itself in the array, tuple or generic type it is.
    Reference {
        target: TypeId,
        node: Option<crate::symbol::Decl>,
        mapper: Option<crate::mapper::MapperId>,
        resolved_type_arguments: Option<Vec<TypeId>>,
    },
    /// A type literal, a function type, an object literal, a class's static
    /// side: an object type named by the symbol whose members it has, under a
    /// mapper where it was instantiated. `decl` is the syntax it was made
    /// from and `target` the uninstantiated original, which together key its
    /// instantiations (`getObjectTypeInstantiation`).
    Anonymous {
        mapper: Option<crate::mapper::MapperId>,
        decl: Option<crate::symbol::Decl>,
        target: Option<TypeId>,
    },
    /// The array a `let x = []` holds as pushes and index assignments grow
    /// it, which flow analysis finalizes and nothing else sees.
    EvolvingArray { element: TypeId },
    /// `{ [P in K]: T }`, read from its declaration under a mapper.
    Mapped { decl: crate::symbol::Decl, mapper: Option<crate::mapper::MapperId>, target: Option<TypeId> },
    /// What a homomorphic mapped type was applied to, inferred back from
    /// the source it produced (`ReverseMappedType`).
    ReverseMapped { source: TypeId, mapped: TypeId, constraint: TypeId },
}

#[derive(Clone, Debug)]
pub enum TypeData {
    Intrinsic { name: &'static str },
    Literal { value: Literal, fresh: Option<TypeId>, regular: Option<TypeId> },
    /// An enum member whose value is not known, or an enum with no members
    /// (`createComputedEnumType`).
    ComputedEnum { fresh: Option<TypeId>, regular: Option<TypeId> },
    UniqueSymbol { name: String },
    Union { types: Vec<TypeId>, origin: Option<TypeId> },
    Intersection { types: Vec<TypeId> },
    Object(ObjectKind),
    TypeParameter { constraint: Option<TypeId>, is_this: bool, target: Option<TypeId>, mapper: Option<crate::mapper::MapperId> },
    Index { target: TypeId },
    /// `access_flags` holds only `AccessFlags.Persistent`: whether a read
    /// under `noUncheckedIndexedAccess` adds `undefined` once resolved.
    IndexedAccess { object: TypeId, index: TypeId, access_flags: u32 },
    /// `T extends U ? X : Y` left unresolved: its root names the syntax and
    /// what it was resolved against, the mapper what it is instantiated with.
    Conditional { root: u32, check: TypeId, extends: TypeId, mapper: Option<crate::mapper::MapperId>, combined: Option<crate::mapper::MapperId> },
    /// `T` known to be a `U` where it is read, in a conditional's true branch.
    Substitution { base: TypeId, constraint: TypeId },
    /// `` `a${T}b` ``: one more text than types.
    TemplateLiteral { texts: Vec<String>, types: Vec<TypeId> },
    /// `Uppercase<T>` and the other intrinsic string mappings of a generic.
    StringMapping { symbol: SymbolId, target: TypeId },
}

/// A type alias a type was reached through, which is what it prints as.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Alias {
    pub symbol: SymbolId,
    pub args: Vec<TypeId>,
}

#[derive(Clone, Debug)]
pub struct Type {
    pub flags: TypeFlags,
    pub object_flags: ObjectFlags,
    pub symbol: Option<SymbolId>,
    pub alias: Option<Alias>,
    pub data: TypeData,
}

impl Type {
    pub fn new(flags: TypeFlags, data: TypeData) -> Self {
        Type { flags, object_flags: ObjectFlags::NONE, symbol: None, alias: None, data }
    }

    /// A union's or an intersection's constituents, or nothing.
    pub fn types(&self) -> &[TypeId] {
        match &self.data {
            TypeData::Union { types, .. } | TypeData::Intersection { types } => types,
            _ => &[],
        }
    }
}

/// A parameter list and a return type, with the type parameters a call
/// infers (`Signature` in the Go source).
#[derive(Clone, Debug, Default)]
pub struct Signature {
    pub declaration: Option<crate::symbol::Decl>,
    pub type_parameters: Vec<TypeId>,
    pub this_parameter: Option<SymbolId>,
    pub parameters: Vec<SymbolId>,
    pub min_argument_count: usize,
    pub has_rest: bool,
    pub resolved_return: Option<TypeId>,
    /// Where it was instantiated, the generic one and the mapper.
    pub target: Option<SignatureId>,
    pub mapper: Option<crate::mapper::MapperId>,
    pub is_construct: bool,
    pub is_abstract: bool,
    /// `SignatureFlagsHasLiteralTypes`: a parameter annotated with a literal
    /// type, which overload resolution tries first.
    pub has_literal_types: bool,
    /// `SignatureFlagsIsNonInferrable`.
    pub non_inferrable: bool,
    /// `CompositeSignature`: the signatures of a union's or an
    /// intersection's members this one stands for, and which of the two.
    pub composite: Option<(bool, Vec<SignatureId>)>,
}

/// An index signature: `[key: string]: T`.
#[derive(Clone, Debug)]
pub struct IndexInfo {
    pub key: TypeId,
    pub value: TypeId,
    pub readonly: bool,
    pub declaration: Option<crate::symbol::Decl>,
}

/// What an object type has, once its declarations, bases and mapper have been
/// read (`resolveStructuredTypeMembers`).
#[derive(Clone, Debug, Default)]
pub struct Resolved {
    /// In declaration order, which is the order `typeToString` prints them.
    pub properties: Vec<SymbolId>,
    /// First property symbol by name, kept in sync with `properties` for O(1) lookups.
    pub property_map: rustc_hash::FxHashMap<String, SymbolId>,
    pub call_signatures: Vec<SignatureId>,
    pub construct_signatures: Vec<SignatureId>,
    pub index_infos: Vec<IndexInfo>,
}

impl Resolved {
    pub fn build_property_map(properties: &[SymbolId], symbols: &crate::binder::Symbols) -> rustc_hash::FxHashMap<String, SymbolId> {
        let mut map = rustc_hash::FxHashMap::with_capacity_and_hasher(properties.len(), Default::default());
        for &p in properties {
            map.entry(symbols.get(p).name.clone()).or_insert(p);
        }
        map
    }

    pub fn from_properties(
        properties: Vec<SymbolId>,
        call_signatures: Vec<SignatureId>,
        construct_signatures: Vec<SignatureId>,
        index_infos: Vec<IndexInfo>,
        symbols: &crate::binder::Symbols,
    ) -> Self {
        let property_map = Self::build_property_map(&properties, symbols);
        Self { properties, property_map, call_signatures, construct_signatures, index_infos }
    }

    pub fn push_property(&mut self, id: SymbolId, name: String) {
        self.properties.push(id);
        self.property_map.entry(name).or_insert(id);
    }

    pub fn set_properties(&mut self, properties: Vec<SymbolId>, symbols: &crate::binder::Symbols) {
        self.property_map = Self::build_property_map(&properties, symbols);
        self.properties = properties;
    }
}
