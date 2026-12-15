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
    /// A `unique symbol`, by its name and the declaration that made it.
    UniqueSymbol(String, Option<Decl>),
    /// `` `${number} day` `` and `Uppercase<string>`: a pattern over
    /// strings with a hole no literal fills.
    StringPattern,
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
    /// A class itself as a value, `typeof A`: its constructor and statics.
    ClassStatic { name: String, declaration: Decl },
    /// A source file's module namespace, `typeof import("./a")`.
    Namespace(crate::symbol::FileId),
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
    /// `...T[]`, where `t` is the element type.
    pub rest: bool,
    /// `...T`, where `t` is the tuple or array spread.
    pub variadic: bool,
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
    /// Each type parameter's name and constraint, where it has one.
    pub type_parameters: Vec<(String, Option<TypeId>)>,
}

/// What a call of a function proves: `x is T`, `this is T`, `asserts x`.
#[derive(Clone, Debug)]
pub struct PredicateView {
    /// Which parameter, for one about a parameter.
    pub parameter: Option<usize>,
    pub on_this: bool,
    pub asserts: bool,
    /// `None` for a bare `asserts x`, which proves only that it is there.
    pub t: Option<TypeId>,
}

impl Checker<'_> {
    /// What calling the function at `node` proves, written or inferred from
    /// its body, where it has one signature that proves something.
    pub fn predicate_at(&mut self, f: crate::symbol::FileId, node: oxc_syntax::node::NodeId) -> Option<PredicateView> {
        let t = self.type_at_node(f, node)?;
        let [s] = self.get_signatures_of_type(t, false)[..] else { return None };
        let p = self.get_type_predicate_of_signature(s)?;
        use crate::flow::PredicateKind;
        Some(PredicateView {
            parameter: p.parameter_index,
            on_this: matches!(p.kind, PredicateKind::This | PredicateKind::AssertsThis),
            asserts: matches!(p.kind, PredicateKind::AssertsThis | PredicateKind::AssertsIdentifier),
            t: p.ty,
        })
    }

    /// What `t` is, one level deep.
    /// The alias a type was written through and the file declaring it,
    /// where the alias takes no arguments.
    pub fn plain_alias(&self, t: TypeId) -> Option<(String, crate::symbol::FileId)> {
        let alias = self.ty(t).alias.as_ref()?;
        if !alias.args.is_empty() {
            return None;
        }
        let sym = self.symbols.get(alias.symbol);
        Some((sym.name.clone(), sym.declarations.first()?.file))
    }

    /// The alias a type is an instantiation of, with the arguments it was
    /// instantiated with, where it has any.
    pub fn generic_alias(&self, t: TypeId) -> Option<(String, crate::symbol::FileId, Vec<TypeId>)> {
        let alias = self.ty(t).alias.as_ref()?;
        if alias.args.is_empty() {
            return None;
        }
        let sym = self.symbols.get(alias.symbol);
        Some((sym.name.clone(), sym.declarations.first()?.file, alias.args.clone()))
    }

    pub fn view(&mut self, t: TypeId) -> TypeView {
        // `NoInfer<T>` and a conditional's substitution hold what their base
        // holds; only inference reads them apart.
        if let TypeData::Substitution { base, .. } = self.ty(t).data {
            return self.view(base);
        }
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
            let declaration = self.ty(t).symbol.and_then(|s| self.symbols.get(s).declarations.first().copied());
            return TypeView::UniqueSymbol(name.clone(), declaration);
        }
        if f.intersects(TypeFlags::TEMPLATE_LITERAL | TypeFlags::STRING_MAPPING) {
            return TypeView::StringPattern;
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
        if f.intersects(TypeFlags::CONDITIONAL | TypeFlags::INDEXED_ACCESS | TypeFlags::SUBSTITUTION) {
            let mut cur = t;
            for _ in 0..8 {
                let cf = self.flags(cur);
                let next = if cf.intersects(TypeFlags::CONDITIONAL) {
                    self.base_constraint_of_type(cur)
                        .filter(|&c| {
                            c != cur
                                && !self
                                    .flags(c)
                                    .intersects(TypeFlags::UNKNOWN | TypeFlags::ANY)
                        })
                        .or_else(|| {
                            let c = self.default_constraint_of_conditional_type(cur);
                            (c != cur).then_some(c)
                        })
                        .or_else(|| self.base_constraint_of_type(cur))
                } else if cf.intersects(TypeFlags::INDEXED_ACCESS | TypeFlags::SUBSTITUTION) {
                    self.base_constraint_of_type(cur)
                } else {
                    break;
                };
                match next {
                    Some(n) if n != cur => cur = n,
                    _ => break,
                }
            }
            if cur != t
                && !self
                    .flags(cur)
                    .intersects(TypeFlags::CONDITIONAL | TypeFlags::INDEXED_ACCESS | TypeFlags::SUBSTITUTION)
            {
                return self.view(cur);
            }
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
                .map(|(t, f)| TupleElement {
                    t: *t,
                    optional: f.intersects(ElementFlags::OPTIONAL),
                    rest: f.intersects(ElementFlags::REST),
                    variadic: f.intersects(ElementFlags::VARIADIC),
                })
                .collect();
            return TypeView::Tuple { elements, readonly: *readonly };
        }
        let symbol = self.ty(t).symbol;
        if let Some(s) = symbol
            && let Some(&file) = self.symbols.symbol_files.get(&s)
        {
            return TypeView::Namespace(file);
        }
        let declaration = |c: &Self, s| c.symbols.get(s).declarations.first().copied();
        enum Kind {
            Reference(TypeId),
            Anonymous,
            Interface,
            Other,
        }
        let kind = match &self.ty(t).data {
            TypeData::Object(ObjectKind::Reference { target, .. }) => Kind::Reference(*target),
            TypeData::Object(ObjectKind::Anonymous { .. }) => Kind::Anonymous,
            TypeData::Object(ObjectKind::Interface { .. }) => Kind::Interface,
            _ => Kind::Other,
        };
        match kind {
            Kind::Reference(target) => {
                let args = self.type_arguments(t);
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
            // `typeof A`: the type of the class symbol, which is its static
            // side rather than an instance.
            Kind::Anonymous
                if let Some(s) = symbol
                    && self.symbols.get(s).flags.intersects(SymbolFlags::CLASS)
                    && let Some(d) = declaration(self, s) =>
            {
                return TypeView::ClassStatic { name: self.symbols.get(s).name.clone(), declaration: d };
            }
            Kind::Interface => {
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
        let props = if self.flags(t).intersects(TypeFlags::UNION_OR_INTERSECTION) {
            self.get_properties_of_type(t)
        } else {
            r.properties.clone()
        };
        let mut out = ObjectView::default();
        for p in props {
            let t = self.get_type_of_symbol(p);
            let readonly = self.is_readonly_symbol(p);
            let sym = self.symbols.get(p);
            out.properties.push(PropertyView {
                name: sym.name.clone(),
                t,
                optional: sym.flags.intersects(SymbolFlags::OPTIONAL),
                readonly,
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
        let (parameters, min_args, rest, type_parameters) = {
            let sig = self.signature(s);
            (sig.parameters.clone(), sig.min_argument_count, sig.has_rest, sig.type_parameters.clone())
        };
        let params = parameters.iter().map(|p| self.get_type_of_symbol(*p)).collect();
        let ret = self.return_type_of_signature(s);
        let type_parameters = type_parameters
            .iter()
            .map(|tp| {
                let name = self.ty(*tp).symbol.map(|s| self.symbols.get(s).name.clone()).unwrap_or_default();
                (name, self.constraint_of_type_parameter(*tp))
            })
            .collect();
        SignatureView { params, min_args, rest, ret, type_parameters }
    }

    /// The call signatures of a type, as the compiler reads them.
    pub fn call_signature_views(&mut self, t: TypeId) -> Vec<SignatureView> {
        let sigs = self.get_signatures_of_type(t, false);
        sigs.into_iter().map(|s| self.signature_view_of(s)).collect()
    }
}
