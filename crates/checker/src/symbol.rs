//! `ast/symbol.go` and `ast/symbolflags.go`: a symbol is everything one name
//! declares, across every declaration that merged into it, and its flags say
//! which meanings (value, type, namespace) it has.

use oxc_syntax::node::NodeId;
use rustc_hash::FxHashMap;

use crate::flags::flags;

flags! {
    SymbolFlags: u32 {
        NONE = 0;
        FUNCTION_SCOPED_VARIABLE = 1 << 0;
        BLOCK_SCOPED_VARIABLE = 1 << 1;
        PROPERTY = 1 << 2;
        ENUM_MEMBER = 1 << 3;
        FUNCTION = 1 << 4;
        CLASS = 1 << 5;
        INTERFACE = 1 << 6;
        CONST_ENUM = 1 << 7;
        REGULAR_ENUM = 1 << 8;
        VALUE_MODULE = 1 << 9;
        NAMESPACE_MODULE = 1 << 10;
        TYPE_LITERAL = 1 << 11;
        OBJECT_LITERAL = 1 << 12;
        METHOD = 1 << 13;
        CONSTRUCTOR = 1 << 14;
        GET_ACCESSOR = 1 << 15;
        SET_ACCESSOR = 1 << 16;
        SIGNATURE = 1 << 17;
        TYPE_PARAMETER = 1 << 18;
        TYPE_ALIAS = 1 << 19;
        EXPORT_VALUE = 1 << 20;
        ALIAS = 1 << 21;
        PROTOTYPE = 1 << 22;
        EXPORT_STAR = 1 << 23;
        OPTIONAL = 1 << 24;
        TRANSIENT = 1 << 25;
        ASSIGNMENT = 1 << 26;
        MODULE_EXPORTS = 1 << 27;
        CONST_ENUM_ONLY_MODULE = 1 << 28;
        REPLACEABLE_BY_METHOD = 1 << 29;
        GLOBAL_LOOKUP = 1 << 30;

        ENUM = (1 << 8) | (1 << 7);
        VARIABLE = (1 << 0) | (1 << 1);
        ACCESSOR = (1 << 15) | (1 << 16);
        MODULE = (1 << 9) | (1 << 10);
        VALUE = (1 << 0) | (1 << 1) | (1 << 2) | (1 << 3) | (1 << 12) | (1 << 4) | (1 << 5)
            | (1 << 8) | (1 << 7) | (1 << 9) | (1 << 13) | (1 << 15) | (1 << 16);
        TYPE = (1 << 5) | (1 << 6) | (1 << 8) | (1 << 7) | (1 << 3) | (1 << 11) | (1 << 18) | (1 << 19);
        NAMESPACE = (1 << 9) | (1 << 10) | (1 << 8) | (1 << 7);
        PROPERTY_OR_ACCESSOR = (1 << 2) | (1 << 15) | (1 << 16);
        CLASS_MEMBER = (1 << 13) | (1 << 15) | (1 << 16) | (1 << 2);
        BLOCK_SCOPED = (1 << 1) | (1 << 5) | (1 << 8) | (1 << 7);
        MODULE_MEMBER = (1 << 0) | (1 << 1) | (1 << 4) | (1 << 5) | (1 << 6) | (1 << 8) | (1 << 7)
            | (1 << 9) | (1 << 10) | (1 << 19) | (1 << 21);
    }
}

flags! {
    /// `CheckFlags`, which only a symbol the checker made carries.
    CheckFlags: u32 {
        NONE = 0;
        INSTANTIATED = 1 << 0;
        SYNTHETIC_PROPERTY = 1 << 1;
        SYNTHETIC_METHOD = 1 << 2;
        READONLY = 1 << 3;
        READ_PARTIAL = 1 << 4;
        WRITE_PARTIAL = 1 << 5;
        HAS_NON_UNIFORM_TYPE = 1 << 6;
        HAS_LITERAL_PART = 1 << 7;
        CONTAINS_PUBLIC = 1 << 8;
        CONTAINS_PROTECTED = 1 << 9;
        CONTAINS_PRIVATE = 1 << 10;
        CONTAINS_STATIC = 1 << 11;
        LATE = 1 << 12;
        REVERSE_MAPPED = 1 << 13;
        OPTIONAL_PARAMETER = 1 << 14;
        REST_PARAMETER = 1 << 15;
        DEFERRED_TYPE = 1 << 16;
        HAS_NEVER_TYPE = 1 << 17;
        MAPPED = 1 << 18;
        STRIP_OPTIONAL = 1 << 19;
        UNRESOLVED = 1 << 20;

        PARTIAL = (1 << 4) | (1 << 5);
    }
}

/// A file of the program, by its index in [`crate::Program::files`].
pub type FileId = u32;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub struct SymbolId(pub u32);

/// A declaration: a node of one file, which that file's `Semantic` turns back
/// into syntax.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub struct Decl {
    pub file: FileId,
    pub node: NodeId,
}

pub type SymbolTable = FxHashMap<String, SymbolId>;

/// Names the binder gives what has none in the source.
pub mod internal {
    pub const CALL: &str = "\u{FE}call";
    pub const CONSTRUCTOR: &str = "\u{FE}constructor";
    pub const NEW: &str = "\u{FE}new";
    pub const INDEX: &str = "\u{FE}index";
    pub const TYPE: &str = "\u{FE}type";
    pub const OBJECT: &str = "\u{FE}object";
    pub const CLASS: &str = "\u{FE}class";
    pub const FUNCTION: &str = "\u{FE}function";
    pub const DEFAULT: &str = "default";
    /// What `export = x` makes the module, in place of its exports.
    pub const EXPORT_EQUALS: &str = "export=";
}

#[derive(Clone, Debug, Default)]
pub struct Symbol {
    pub flags: SymbolFlags,
    pub check_flags: CheckFlags,
    pub name: String,
    pub declarations: Vec<Decl>,
    pub value_declaration: Option<Decl>,
    /// Instance members of a class or interface, properties of a type or
    /// object literal.
    pub members: Option<SymbolTable>,
    /// Exports of a module, static members of a class, members of an enum.
    pub exports: Option<SymbolTable>,
    pub parent: Option<SymbolId>,
}

impl Symbol {
    pub fn new(flags: SymbolFlags, name: impl Into<String>) -> Self {
        Self { flags, name: name.into(), ..Self::default() }
    }

    /// Records one more declaration, the first value declaration being the
    /// one a value's type is read from (`addDeclarationToSymbol`).
    pub fn add_declaration(&mut self, decl: Decl, flags: SymbolFlags) {
        self.flags |= flags;
        if !self.declarations.contains(&decl) {
            self.declarations.push(decl);
        }
        if flags.intersects(SymbolFlags::VALUE) && self.value_declaration.is_none() {
            self.value_declaration = Some(decl);
        }
        if flags.intersects(SymbolFlags::CLASS | SymbolFlags::ENUM | SymbolFlags::MODULE | SymbolFlags::VARIABLE)
            && self.exports.is_none()
        {
            self.exports = Some(SymbolTable::default());
        }
        if flags.intersects(SymbolFlags::CLASS | SymbolFlags::INTERFACE | SymbolFlags::TYPE_LITERAL | SymbolFlags::OBJECT_LITERAL)
            && self.members.is_none()
        {
            self.members = Some(SymbolTable::default());
        }
    }
}

/// What a declaration may not share a name with (`*Excludes` in
/// `symbolflags.go`).
pub fn excludes(flags: SymbolFlags) -> SymbolFlags {
    use SymbolFlags as F;
    let value = F::VALUE;
    let ty = F::TYPE;
    if flags.intersects(F::FUNCTION_SCOPED_VARIABLE) {
        value.without(F::FUNCTION_SCOPED_VARIABLE)
    } else if flags.intersects(F::BLOCK_SCOPED_VARIABLE) {
        value
    } else if flags.intersects(F::PROPERTY) {
        value.without(F::PROPERTY | F::ACCESSOR)
    } else if flags.intersects(F::ENUM_MEMBER) {
        value | ty
    } else if flags.intersects(F::FUNCTION) {
        value.without(F::FUNCTION | F::VALUE_MODULE | F::CLASS)
    } else if flags.intersects(F::CLASS) {
        (value | ty).without(F::VALUE_MODULE | F::INTERFACE | F::FUNCTION)
    } else if flags.intersects(F::INTERFACE) {
        ty.without(F::INTERFACE | F::CLASS)
    } else if flags.intersects(F::REGULAR_ENUM) {
        (value | ty).without(F::REGULAR_ENUM | F::VALUE_MODULE)
    } else if flags.intersects(F::CONST_ENUM) {
        (value | ty).without(F::CONST_ENUM)
    } else if flags.intersects(F::VALUE_MODULE) {
        value.without(F::FUNCTION | F::CLASS | F::REGULAR_ENUM | F::VALUE_MODULE)
    } else if flags.intersects(F::METHOD) {
        value.without(F::METHOD)
    } else if flags.intersects(F::GET_ACCESSOR) {
        value.without(F::SET_ACCESSOR | F::PROPERTY)
    } else if flags.intersects(F::SET_ACCESSOR) {
        value.without(F::GET_ACCESSOR | F::PROPERTY)
    } else if flags.intersects(F::TYPE_PARAMETER) {
        ty.without(F::TYPE_PARAMETER)
    } else if flags.intersects(F::TYPE_ALIAS) {
        ty
    } else if flags.intersects(F::ALIAS) {
        F::ALIAS
    } else {
        F::NONE
    }
}
