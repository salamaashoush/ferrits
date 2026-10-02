//! What a checked type is, as the compiler reads it to decide how a value of
//! it is held. A type here is `tsc`'s graph; the view is one level of it, its
//! parts named by `TypeId` so the reader walks only as deep as it needs.

use crate::checker::Checker;
use crate::symbol::{Decl, SymbolFlags};
use crate::types::*;

/// One level of a type.
#[derive(Clone, Debug)]
pub enum TypeView {
    Any,
    Unknown,
    Never,
    Void,
    Undefined,
    Null,
    String,
    Number,
    BigInt,
    Boolean,
    EsSymbol,
    NonPrimitive,
    UniqueSymbol(String),
    StringLiteral(String),
    NumberLiteral(f64),
    BigIntLiteral(String),
    BooleanLiteral(bool),
    /// An enum or an enum member, by the values it may hold.
    Enum(Vec<TypeId>),
    Union(Vec<TypeId>),
    Intersection(Vec<TypeId>),
    /// `T[]` and `readonly T[]`.
    Array { element: TypeId, readonly: bool },
    Tuple { elements: Vec<TupleElement>, readonly: bool },
    /// An instance of a class, by the declaration that names it.
    Class { name: String, declaration: Decl, args: Vec<TypeId> },
    /// A reference to a generic interface the standard library or the
    /// program declares, `Promise<T>`, `Map<K, V>`, by name and arguments.
    Reference { name: String, declaration: Option<Decl>, from_lib: bool, args: Vec<TypeId> },
    /// Any other object type: its properties, signatures and index
    /// signatures.
    Object(ObjectView),
    TypeParameter(String),
    /// A type the compiler has no view of yet, by how it prints.
    Other(String),
}

#[derive(Clone, Debug)]
pub struct TupleElement {
    pub t: TypeId,
    pub optional: bool,
    pub rest: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ObjectView {
    pub properties: Vec<PropertyView>,
    pub calls: Vec<SignatureView>,
    pub constructs: Vec<SignatureView>,
    pub string_index: Option<TypeId>,
    pub number_index: Option<TypeId>,
}

#[derive(Clone, Debug)]
pub struct PropertyView {
    pub name: String,
    pub t: TypeId,
    pub optional: bool,
    pub readonly: bool,
    pub method: bool,
}

#[derive(Clone, Debug)]
pub struct SignatureView {
    pub params: Vec<TypeId>,
    pub min_args: usize,
    pub rest: bool,
    pub ret: TypeId,
    pub type_parameters: usize,
}

impl Checker<'_> {
    /// What `t` is, one level deep.
    pub fn view(&mut self, t: TypeId) -> TypeView {
        let f = self.flags(t);
        if f.intersects(TypeFlags::ANY) {
            return TypeView::Any;
        }
        if f.intersects(TypeFlags::UNKNOWN) {
            return TypeView::Unknown;
        }
        if f.intersects(TypeFlags::NEVER) {
            return TypeView::Never;
        }
        if f.intersects(TypeFlags::VOID) {
            return TypeView::Void;
        }
        if f.intersects(TypeFlags::UNDEFINED) {
            return TypeView::Undefined;
        }
        if f.intersects(TypeFlags::NULL) {
            return TypeView::Null;
        }
        if f.intersects(TypeFlags::UNION) {
            let members = self.ty(t).types().to_vec();
            if f.intersects(TypeFlags::ENUM_LITERAL) {
                return TypeView::Enum(members);
            }
            return TypeView::Union(members);
        }
        if f.intersects(TypeFlags::INTERSECTION) {
            return TypeView::Intersection(self.ty(t).types().to_vec());
        }
        if let TypeData::Literal { value, .. } = &self.ty(t).data {
            let value = value.clone();
            if f.intersects(TypeFlags::ENUM_LITERAL) {
                return TypeView::Enum(vec![t]);
            }
            return match value {
                Literal::Str(s) => TypeView::StringLiteral(s),
                Literal::Num(bits) => TypeView::NumberLiteral(f64::from_bits(bits)),
                Literal::BigInt(b) => TypeView::BigIntLiteral(b),
                Literal::Bool(b) => TypeView::BooleanLiteral(b),
            };
        }
        if f.intersects(TypeFlags::STRING) {
            return TypeView::String;
        }
        if f.intersects(TypeFlags::NUMBER) {
            return TypeView::Number;
        }
        if f.intersects(TypeFlags::BIG_INT) {
            return TypeView::BigInt;
        }
        if f.intersects(TypeFlags::BOOLEAN) {
            return TypeView::Boolean;
        }
        if f.intersects(TypeFlags::ENUM) {
            return TypeView::Enum(vec![t]);
        }
        if f.intersects(TypeFlags::ES_SYMBOL) {
            return TypeView::EsSymbol;
        }
        if let TypeData::UniqueSymbol { name } = &self.ty(t).data {
            return TypeView::UniqueSymbol(name.clone());
        }
        if f.intersects(TypeFlags::NON_PRIMITIVE) {
            return TypeView::NonPrimitive;
        }
        if f.intersects(TypeFlags::TYPE_PARAMETER) {
            let name = self.ty(t).symbol.map(|s| self.symbols.get(s).name.clone()).unwrap_or_default();
            return TypeView::TypeParameter(name);
        }
        if f.intersects(TypeFlags::OBJECT) {
            return self.view_object(t);
        }
        TypeView::Other(self.type_to_string(t))
    }

    fn view_object(&mut self, t: TypeId) -> TypeView {
        if let Some(element) = self.array_element_type(t) {
            let readonly = self.is_readonly_array_type(t);
            return TypeView::Array { element, readonly };
        }
        if self.is_tuple_type(t) {
            let args = self.type_arguments(t);
            let TypeData::Object(ObjectKind::Reference { target, .. }) = self.ty(t).data else { return TypeView::Other(self.type_to_string(t)) };
            let TypeData::Object(ObjectKind::TupleTarget { element_flags, readonly, .. }) = &self.ty(target).data else {
                return TypeView::Other(self.type_to_string(t));
            };
            let elements = args
                .iter()
                .zip(element_flags)
                .map(|(t, f)| TupleElement { t: *t, optional: f.intersects(ElementFlags::OPTIONAL), rest: f.intersects(ElementFlags::VARIABLE) })
                .collect();
            return TypeView::Tuple { elements, readonly: *readonly };
        }
        let symbol = self.ty(t).symbol;
        let declaration = |c: &Self, s| c.symbols.get(s).declarations.first().copied();
        match self.ty(t).data.clone() {
            TypeData::Object(ObjectKind::Reference { target, args }) => {
                if let Some(s) = self.ty(target).symbol {
                    let sym = self.symbols.get(s);
                    let name = sym.name.clone();
                    let d = declaration(self, s);
                    if sym.flags.intersects(SymbolFlags::CLASS)
                        && let Some(d) = d
                    {
                        return TypeView::Class { name, declaration: d, args };
                    }
                    let from_lib = d.is_some_and(|d| self.files[d.file as usize].name.starts_with("lib."));
                    return TypeView::Reference { name, declaration: d, from_lib, args };
                }
            }
            TypeData::Object(ObjectKind::Interface { .. }) => {
                if let Some(s) = symbol {
                    let sym = self.symbols.get(s);
                    let name = sym.name.clone();
                    let d = declaration(self, s);
                    if sym.flags.intersects(SymbolFlags::CLASS)
                        && let Some(d) = d
                    {
                        return TypeView::Class { name, declaration: d, args: Vec::new() };
                    }
                    let from_lib = d.is_some_and(|d| self.files[d.file as usize].name.starts_with("lib."));
                    return TypeView::Reference { name, declaration: d, from_lib, args: Vec::new() };
                }
            }
            _ => {}
        }
        TypeView::Object(self.object_view(t))
    }

    /// The members of an object type, its properties in declaration order.
    pub fn object_view(&mut self, t: TypeId) -> ObjectView {
        let r = self.resolve_structured_type_members(t);
        let mut out = ObjectView::default();
        for p in r.properties.clone() {
            let sym = self.symbols.get(p).clone();
            let pt = self.get_type_of_symbol(p);
            out.properties.push(PropertyView {
                name: sym.name.clone(),
                t: pt,
                optional: sym.flags.intersects(SymbolFlags::OPTIONAL),
                readonly: self.is_readonly_symbol(p),
                method: sym.flags.intersects(SymbolFlags::METHOD),
            });
        }
        for (list, sigs) in [(&mut out.calls, r.call_signatures.clone()), (&mut out.constructs, r.construct_signatures.clone())] {
            for s in sigs {
                list.push(self.signature_view_of(s));
            }
        }
        for info in &r.index_infos {
            if info.key == self.string {
                out.string_index = Some(info.value);
            } else if info.key == self.number {
                out.number_index = Some(info.value);
            }
        }
        out
    }

    fn signature_view_of(&mut self, s: crate::types::SignatureId) -> SignatureView {
        let sig = self.signature(s).clone();
        let params = sig.parameters.iter().map(|p| self.get_type_of_symbol(*p)).collect();
        let ret = self.return_type_of_signature(s);
        SignatureView { params, min_args: sig.min_argument_count, rest: sig.has_rest, ret, type_parameters: sig.type_parameters.len() }
    }

    /// The call signatures of a type, as the compiler reads them.
    pub fn call_signature_views(&mut self, t: TypeId) -> Vec<SignatureView> {
        let sigs = self.get_signatures_of_type(t, false);
        sigs.into_iter().map(|s| self.signature_view_of(s)).collect()
    }
}
