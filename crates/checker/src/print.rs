//! `typeToString`: a type as `tsc` prints it, which is what makes "the same
//! type" testable as string equality against `tsc`'s own answer.

use std::fmt::Write as _;

use crate::checker::Checker;
use crate::symbol::{SymbolFlags, SymbolId};
use crate::types::*;

/// What the position being printed needs a type in it to be wrapped for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ctx {
    Top,
    /// A union member: a function type needs parentheses.
    Union,
    /// An intersection member: a union does too.
    Intersection,
    /// An array's element: any union, intersection or function does.
    Element,
}

impl Checker<'_> {
    /// A symbol's name as a type prints it: qualified by the namespaces it
    /// was declared in (`symbolToString` from outside them).
    pub fn qualified_name(&self, s: SymbolId) -> String {
        let sym = self.symbols.get(s);
        match sym.parent {
            Some(p)
                if self.symbols.get(p).flags.intersects(SymbolFlags::MODULE)
                    && !self.symbols.get(p).name.starts_with('"') =>
            {
                format!("{}.{}", self.qualified_name(p), sym.name)
            }
            _ => sym.name.clone(),
        }
    }

    pub fn type_to_string(&mut self, t: TypeId) -> String {
        let mut seen = Vec::new();
        self.print(t, Ctx::Top, &mut seen)
    }

    fn print(&mut self, t: TypeId, ctx: Ctx, seen: &mut Vec<TypeId>) -> String {
        let ty = self.ty(t).clone();
        if let Some(alias) = &ty.alias {
            let name = self.qualified_name(alias.symbol);
            if alias.args.is_empty() {
                return name;
            }
            let args: Vec<String> = alias.args.iter().map(|a| self.print(*a, Ctx::Top, seen)).collect();
            return format!("{name}<{}>", args.join(", "));
        }
        if t == self.boolean {
            return "boolean".to_string();
        }
        if let TypeData::Union { origin: Some(origin), .. } = &ty.data {
            return self.print(*origin, ctx, seen);
        }
        match &ty.data {
            TypeData::Intrinsic { name } => (if *name == "error" { "any" } else { name }).to_string(),
            TypeData::Literal { value, .. } => literal_text(value),
            TypeData::UniqueSymbol { name } => format!("typeof {name}"),
            TypeData::Union { types, .. } => {
                let parts = self.format_union_types(types);
                let text: Vec<String> = parts.iter().map(|p| self.print(*p, Ctx::Union, seen)).collect();
                let s = text.join(" | ");
                if matches!(ctx, Ctx::Intersection | Ctx::Element) && parts.len() > 1 { format!("({s})") } else { s }
            }
            TypeData::Intersection { types } => {
                let text: Vec<String> = types.iter().map(|p| self.print(*p, Ctx::Intersection, seen)).collect();
                let s = text.join(" & ");
                if ctx == Ctx::Element { format!("({s})") } else { s }
            }
            TypeData::TypeParameter { is_this: true, .. } => "this".to_string(),
            TypeData::TypeParameter { .. } => ty.symbol.map(|s| self.symbols.get(s).name.clone()).unwrap_or_else(|| "T".into()),
            TypeData::Index { target } => format!("keyof {}", self.print(*target, Ctx::Element, seen)),
            TypeData::IndexedAccess { object, index } => {
                format!("{}[{}]", self.print(*object, Ctx::Element, seen), self.print(*index, Ctx::Top, seen))
            }
            TypeData::Object(kind) => self.print_object(t, &ty, kind, ctx, seen),
        }
    }

    /// `formatUnionTypes`: `true | false` as `boolean`, and `null` and
    /// `undefined` moved to the end.
    fn format_union_types(&self, types: &[TypeId]) -> Vec<TypeId> {
        let mut out = Vec::new();
        let mut flags = TypeFlags::NONE;
        let mut i = 0;
        while i < types.len() {
            let t = types[i];
            let f = self.flags(t);
            flags |= f;
            if !f.intersects(TypeFlags::NULLABLE) {
                if f.intersects(TypeFlags::BOOLEAN_LITERAL)
                    && i + 2 <= types.len()
                    && self.get_regular_type(types[i + 1]) == self.true_
                {
                    out.push(self.boolean);
                    i += 2;
                    continue;
                }
                out.push(t);
            }
            i += 1;
        }
        if flags.intersects(TypeFlags::NULL) {
            out.push(self.null);
        }
        if flags.intersects(TypeFlags::UNDEFINED) {
            out.push(self.undefined);
        }
        out
    }

    fn print_object(&mut self, t: TypeId, ty: &Type, kind: &ObjectKind, ctx: Ctx, seen: &mut Vec<TypeId>) -> String {
        match kind {
            ObjectKind::Reference { target, args } => {
                if let TypeData::Object(ObjectKind::TupleTarget { element_flags, readonly, labels, .. }) = self.ty(*target).data.clone() {
                    let mut parts = Vec::new();
                    for (i, (a, f)) in args.iter().zip(&element_flags).enumerate() {
                        let label = labels.get(i).cloned().flatten();
                        let text = if f.intersects(ElementFlags::REST) {
                            format!("...{}[]", self.print(*a, Ctx::Element, seen))
                        } else if f.intersects(ElementFlags::VARIADIC) {
                            format!("...{}", self.print(*a, Ctx::Top, seen))
                        } else {
                            self.print(*a, Ctx::Top, seen)
                        };
                        let opt = f.intersects(ElementFlags::OPTIONAL);
                        parts.push(match (label, opt) {
                            (Some(l), true) => format!("{l}?: {text}"),
                            (Some(l), false) if f.intersects(ElementFlags::VARIABLE) => format!("...{l}: {}", text.trim_start_matches("...")),
                            (Some(l), false) => format!("{l}: {text}"),
                            (None, true) => format!("{text}?"),
                            (None, false) => text,
                        });
                    }
                    let s = format!("[{}]", parts.join(", "));
                    return if readonly { format!("readonly {s}") } else { s };
                }
                if let Some(e) = self.array_element_type(t) {
                    let readonly = self.ty(*target).symbol.is_some_and(|s| self.symbols.get(s).name == "ReadonlyArray");
                    let s = format!("{}[]", self.print(e, Ctx::Element, seen));
                    return if readonly { format!("readonly {s}") } else { s };
                }
                let name = ty.symbol.map(|s| self.qualified_name(s)).unwrap_or_default();
                let params = self.interface_type_parameters(*target);
                // Arguments that are the target's own parameters print as the
                // bare name, the declared type seen from inside.
                if args.is_empty() || args == &params {
                    return name;
                }
                let text: Vec<String> = args.iter().map(|a| self.print(*a, Ctx::Top, seen)).collect();
                format!("{name}<{}>", text.join(", "))
            }
            ObjectKind::Interface { .. } | ObjectKind::TupleTarget { .. } => {
                ty.symbol.map(|s| self.qualified_name(s)).unwrap_or_default()
            }
            ObjectKind::Anonymous { .. } => {
                if let Some(s) = ty.symbol {
                    let sym = self.symbols.get(s);
                    if sym.flags.intersects(SymbolFlags::CLASS | SymbolFlags::ENUM | SymbolFlags::VALUE_MODULE) {
                        return format!("typeof {}", self.qualified_name(s));
                    }
                }
                if seen.contains(&t) {
                    return "...".to_string();
                }
                seen.push(t);
                let s = self.print_anonymous(t, ctx, seen);
                seen.pop();
                s
            }
            ObjectKind::EvolvingArray { element } => format!("{}[]", self.print(*element, Ctx::Element, seen)),
        }
    }

    fn print_anonymous(&mut self, t: TypeId, ctx: Ctx, seen: &mut Vec<TypeId>) -> String {
        let r = self.resolve_structured_type_members(t);
        if r.properties.is_empty() && r.index_infos.is_empty() {
            if r.call_signatures.len() == 1 && r.construct_signatures.is_empty() {
                let s = self.signature_to_string(r.call_signatures[0], true, seen);
                return if matches!(ctx, Ctx::Union | Ctx::Intersection | Ctx::Element) { format!("({s})") } else { s };
            }
            if r.construct_signatures.len() == 1 && r.call_signatures.is_empty() {
                let s = format!("new {}", self.signature_to_string(r.construct_signatures[0], true, seen));
                return if matches!(ctx, Ctx::Union | Ctx::Intersection | Ctx::Element) { format!("({s})") } else { s };
            }
            if r.call_signatures.is_empty() && r.construct_signatures.is_empty() {
                return "{}".to_string();
            }
        }
        let mut members = Vec::new();
        for s in &r.call_signatures {
            members.push(format!("{};", self.signature_to_string(*s, false, seen)));
        }
        for s in &r.construct_signatures {
            members.push(format!("new {};", self.signature_to_string(*s, false, seen)));
        }
        for i in &r.index_infos {
            let key = self.print(i.key, Ctx::Top, seen);
            let value = self.print(i.value, Ctx::Top, seen);
            let ro = if i.readonly { "readonly " } else { "" };
            members.push(format!("{ro}[x: {key}]: {value};"));
        }
        for p in &r.properties {
            members.push(self.property_to_string(*p, seen));
        }
        format!("{{ {} }}", members.join(" "))
    }

    fn property_to_string(&mut self, p: SymbolId, seen: &mut Vec<TypeId>) -> String {
        let sym = self.symbols.get(p).clone();
        let optional = sym.flags.intersects(SymbolFlags::OPTIONAL);
        let q = if optional { "?" } else { "" };
        let name = property_name_text(&sym.name);
        if sym.flags.intersects(SymbolFlags::METHOD) {
            let t = self.get_type_of_symbol(p);
            let r = self.resolve_structured_type_members(t);
            if !r.call_signatures.is_empty() {
                let sigs: Vec<String> =
                    r.call_signatures.iter().map(|s| format!("{name}{q}{};", self.signature_to_string(*s, false, seen))).collect();
                return sigs.join(" ");
            }
        }
        let mut t = self.get_type_of_symbol(p);
        if optional {
            t = self.remove_undefined(t);
        }
        let ro = if self.is_readonly_symbol(p) { "readonly " } else { "" };
        format!("{ro}{name}{q}: {};", self.print(t, Ctx::Top, seen))
    }

    fn is_readonly_symbol(&self, p: SymbolId) -> bool {
        let Some(d) = self.symbols.get(p).declarations.first().copied() else { return false };
        match self.kind(d) {
            oxc_ast::AstKind::TSPropertySignature(s) => s.readonly,
            oxc_ast::AstKind::PropertyDefinition(s) => s.readonly,
            _ => false,
        }
    }

    pub fn remove_undefined(&mut self, t: TypeId) -> TypeId {
        if !self.flags(t).intersects(TypeFlags::UNION) {
            return t;
        }
        let kept: Vec<TypeId> = self.ty(t).types().iter().copied().filter(|m| *m != self.undefined).collect();
        if kept.len() == self.ty(t).types().len() {
            return t;
        }
        let alias = self.ty(t).alias.clone();
        if alias.is_some() {
            return t;
        }
        self.get_union_type(&kept)
    }

    /// `(a: T, b?: U) => R`, or `(a: T): R` as a member.
    pub fn signature_to_string(&mut self, s: SignatureId, arrow: bool, seen: &mut Vec<TypeId>) -> String {
        let sig = self.signature(s).clone();
        let mut out = String::new();
        if !sig.type_parameters.is_empty() {
            let tps: Vec<String> = sig.type_parameters.iter().map(|tp| self.type_parameter_to_string(*tp, seen)).collect();
            let _ = write!(out, "<{}>", tps.join(", "));
        }
        let mut params = Vec::new();
        let n = sig.parameters.len();
        for (i, p) in sig.parameters.iter().enumerate() {
            let name = self.symbols.get(*p).name.clone();
            let rest = sig.has_rest && i + 1 == n;
            let optional = !rest && i >= sig.min_argument_count;
            let mut t = self.get_type_of_symbol(*p);
            if optional {
                t = self.remove_undefined(t);
            }
            let text = self.print(t, Ctx::Top, seen);
            params.push(if rest {
                format!("...{name}: {text}")
            } else if optional {
                format!("{name}?: {text}")
            } else {
                format!("{name}: {text}")
            });
        }
        let _ = write!(out, "({})", params.join(", "));
        let ret = self.return_type_of_signature(s);
        let ret = self.print(ret, Ctx::Top, seen);
        if arrow {
            let _ = write!(out, " => {ret}");
        } else {
            let _ = write!(out, ": {ret}");
        }
        out
    }

    fn type_parameter_to_string(&mut self, tp: TypeId, seen: &mut Vec<TypeId>) -> String {
        let name = self.ty(tp).symbol.map(|s| self.symbols.get(s).name.clone()).unwrap_or_else(|| "T".into());
        match self.constraint_of_type_parameter(tp) {
            Some(c) => format!("{name} extends {}", self.print(c, Ctx::Top, seen)),
            None => name,
        }
    }

    /// `getReturnTypeOfSignature`.
    pub fn return_type_of_signature(&mut self, s: SignatureId) -> TypeId {
        let sig = self.signature(s).clone();
        if let Some(r) = sig.resolved_return {
            return r;
        }
        if !self.push_resolution(crate::checker::Resolving::Return(s)) {
            // A return type that needs itself is `any`, as `tsc` reports it.
            return self.any;
        }
        let t = match (sig.target, sig.mapper) {
            (Some(target), Some(m)) => {
                let base = self.return_type_of_signature(target);
                self.instantiate_type(base, Some(m))
            }
            _ => self.inferred_return_type(s),
        };
        self.pop_resolution();
        self.signatures[s.0 as usize].resolved_return = Some(t);
        t
    }
}

fn literal_text(v: &Literal) -> String {
    match v {
        Literal::Str(s) => {
            let mut out = String::from("\"");
            for c in s.chars() {
                match c {
                    '"' => out.push_str("\\\""),
                    '\\' => out.push_str("\\\\"),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    c => out.push(c),
                }
            }
            out.push('"');
            out
        }
        Literal::Num(bits) => crate::binder::number_name(f64::from_bits(*bits)),
        Literal::BigInt(b) => format!("{b}n"),
        Literal::Bool(b) => b.to_string(),
    }
}

/// A property name as a type literal prints it: an identifier as itself,
/// anything else quoted.
fn property_name_text(name: &str) -> String {
    let ident = name.chars().next().is_some_and(|c| c.is_alphabetic() || c == '_' || c == '$')
        && name.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '$');
    let numeric = !name.is_empty() && name.chars().all(|c| c.is_ascii_digit());
    if ident || numeric { name.to_string() } else { format!("\"{name}\"") }
}
