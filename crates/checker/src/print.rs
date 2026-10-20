//! `typeToString`: a type as `tsc` prints it, which is what makes "the same
//! type" testable as string equality against `tsc`'s own answer.

use std::fmt::Write as _;

use crate::checker::Checker;
use crate::symbol::{CheckFlags, SymbolFlags, SymbolId};
use crate::types::*;

/// What the position being printed needs a type in it to be wrapped for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ctx {
    Top,
    /// A conditional type's check or extends type, at `TypePrecedenceUnion`:
    /// a function type needs parentheses.
    Check,
    /// A union member, at `TypePrecedenceTypeOperator`: an intersection or
    /// a function type needs parentheses.
    Union,
    /// An intersection member: a union does too.
    Intersection,
    /// An array's element: any union, intersection or function does.
    Element,
}

impl Checker<'_> {
    /// A symbol's name as a type prints it, its meaning a type's.
    pub fn qualified_name(&self, s: SymbolId) -> String {
        self.qualified_name_for(s, SymbolFlags::TYPE)
    }

    /// A symbol's name qualified by the namespaces it was declared in as
    /// far as its name alone does not reach it from where the type is
    /// printed (`lookupSymbolChain`), and fully from nowhere. The left of a
    /// qualified name is looked up as a namespace, or as a value where the
    /// whole is one (`getQualifiedLeftMeaning`).
    pub(crate) fn qualified_name_for(&self, s: SymbolId, meaning: SymbolFlags) -> String {
        let sym = self.symbols.get(s);
        if sym.check_flags.intersects(CheckFlags::UNRESOLVED) {
            return match sym.parent {
                Some(p) => format!("{}.{}", self.qualified_name_for(p, meaning), sym.name),
                None => sym.name.clone(),
            };
        }
        if let Some(name) = self.accessible_name(s, meaning) {
            return name;
        }
        match sym.parent {
            Some(p) if self.symbols.get(p).flags.intersects(SymbolFlags::MODULE) && !self.symbols.get(p).name.starts_with('"') => {
                let left = crate::accessibility::qualified_left_meaning(meaning);
                format!("{}.{}", self.qualified_name_for(p, left), sym.name)
            }
            _ => sym.name.clone(),
        }
    }

    /// `typeToString` for a type shown at `node`, its names as short as
    /// they can be from there.
    pub fn type_to_string_at(&mut self, t: TypeId, f: crate::symbol::FileId, node: oxc_syntax::node::NodeId) -> String {
        let parent = self.sem(f).nodes().parent_id(node);
        self.ensure_created_scopes(f);
        let saved = self.generic.print_enclosing.replace((f, parent));
        let s = self.type_to_string(t);
        self.generic.print_enclosing = saved;
        s
    }

    /// A type printed inside another, sharing its cycle guard.
    pub(crate) fn print_type_in(&mut self, t: TypeId, seen: &mut Vec<TypeId>) -> String {
        self.print(t, Ctx::Top, seen)
    }

    pub fn type_to_string(&mut self, t: TypeId) -> String {
        let mut seen = Vec::new();
        let saved = std::mem::take(&mut self.generic.print_depths);
        let saved_length = std::mem::take(&mut self.generic.print_length);
        let saved_stack = std::mem::take(&mut self.generic.reverse_mapped_stack);
        let saved_names = std::mem::take(&mut self.generic.print_tp_names);
        let s = self.print(t, Ctx::Top, &mut seen);
        self.generic.print_depths = saved;
        self.generic.print_length = saved_length;
        self.generic.reverse_mapped_stack = saved_stack;
        self.generic.print_tp_names = saved_names;
        s
    }

    /// `visitAndTransformType`'s guard: instantiations of one anonymous
    /// type or conditional nested more than ten deep print as `...`.
    fn print_nested(&mut self, key: crate::generic::PrintIdentity, body: impl FnOnce(&mut Self) -> String) -> String {
        let depth = self.generic.print_depths.get(&key).copied().unwrap_or(0);
        if depth > 10 {
            return self.elided();
        }
        self.generic.print_depths.insert(key, depth + 1);
        let s = body(self);
        self.generic.print_depths.insert(key, depth);
        s
    }

    /// The printer counts what it has written the way the node builder's
    /// `approximateLength` does, by the leaves and names it writes, so a
    /// type that would print without end stops at the builder's limit.
    fn print(&mut self, t: TypeId, ctx: Ctx, seen: &mut Vec<TypeId>) -> String {
        let s = self.print_worker(t, ctx, seen);
        if matches!(
            self.ty(t).data,
            TypeData::Intrinsic { .. } | TypeData::Literal { .. } | TypeData::ComputedEnum { .. } | TypeData::UniqueSymbol { .. } | TypeData::TypeParameter { .. }
        ) {
            self.generic.print_length += s.len();
        }
        s
    }

    /// `checkTruncationLength` under `NoTruncation`, which the baselines
    /// are written with.
    fn truncating(&self) -> bool {
        self.generic.print_length > NO_TRUNCATION_MAXIMUM_LENGTH
    }

    /// `createElidedInformationPlaceholder` under `NoTruncation`: `any`,
    /// its `/*elided*/` comment removed as the baselines' printer removes
    /// comments.
    fn elided(&mut self) -> String {
        self.generic.print_length += 3;
        "any".to_string()
    }

    fn print_worker(&mut self, t: TypeId, ctx: Ctx, seen: &mut Vec<TypeId>) -> String {
        let ty = self.ty(t).clone();
        if let Some(alias) = &ty.alias {
            let name = self.qualified_name(alias.symbol);
            self.generic.print_length += name.len();
            if alias.args.is_empty() {
                return name;
            }
            let args = self.print_type_list(&alias.args, seen);
            return format!("{name}<{args}>");
        }
        if t == self.boolean {
            return "boolean".to_string();
        }
        if let TypeData::Union { origin: Some(origin), .. } = &ty.data {
            return self.print(*origin, ctx, seen);
        }
        match &ty.data {
            TypeData::Intrinsic { name } => (if *name == "error" { "any" } else { name }).to_string(),
            TypeData::Literal { .. } | TypeData::ComputedEnum { .. } if ty.flags.intersects(TypeFlags::ENUM_LIKE) && ty.symbol.is_some() => {
                self.print_enum_like(t, ty.symbol.expect("an enum-like type has a symbol"))
            }
            TypeData::Literal { value, .. } => literal_text(value),
            TypeData::ComputedEnum { .. } => "number".to_string(),
            // The baselines are written with `AllowUniqueESSymbolType`.
            TypeData::UniqueSymbol { .. } => "unique symbol".to_string(),
            TypeData::Union { types, .. } => {
                let parts = self.format_union_types(types);
                let text = self.print_bare_list(&parts, Ctx::Union, seen);
                let s = text.join(" | ");
                if matches!(ctx, Ctx::Intersection | Ctx::Element) && parts.len() > 1 { format!("({s})") } else { s }
            }
            TypeData::Intersection { types } => {
                let text = self.print_bare_list(types, Ctx::Intersection, seen);
                let s = text.join(" & ");
                if matches!(ctx, Ctx::Union | Ctx::Element) && types.len() > 1 { format!("({s})") } else { s }
            }
            TypeData::TypeParameter { is_this: true, .. } => "this".to_string(),
            TypeData::TypeParameter { .. } => {
                let name = self.type_parameter_name(t);
                let is_infer = self.generic.printing_infer.last().is_some_and(|r| self.is_infer_type_parameter_of(t, *r));
                if !is_infer {
                    return name;
                }
                match self.constraint_of_type_parameter(t) {
                    Some(c) => format!("infer {name} extends {}", self.print(c, Ctx::Top, seen)),
                    None => format!("infer {name}"),
                }
            }
            TypeData::Conditional { .. } if self.truncating() => self.elided(),
            TypeData::Conditional { root, check, extends, .. } => {
                let (root, check, extends) = (*root, *check, *extends);
                self.print_nested(crate::generic::PrintIdentity::Conditional(root), |c| c.print_conditional(t, root, check, extends, ctx, seen))
            }
            TypeData::Substitution { base, constraint } if self.flags(*constraint).intersects(TypeFlags::UNKNOWN) => {
                format!("NoInfer<{}>", self.print(*base, Ctx::Top, seen))
            }
            TypeData::Substitution { base, .. } => self.print(*base, ctx, seen),
            TypeData::TemplateLiteral { texts, types } => {
                let mut s = String::from("`");
                s.push_str(&escape_template(&texts[0]));
                for (i, x) in types.iter().enumerate() {
                    let _ = write!(s, "${{{}}}", self.print(*x, Ctx::Top, seen));
                    s.push_str(&escape_template(&texts[i + 1]));
                }
                s.push('`');
                s
            }
            TypeData::StringMapping { symbol, target } => {
                let name = self.symbols.get(*symbol).name.clone();
                format!("{name}<{}>", self.print(*target, Ctx::Top, seen))
            }
            TypeData::Index { target } => format!("keyof {}", self.print(*target, Ctx::Element, seen)),
            TypeData::IndexedAccess { object, index, .. } => {
                format!("{}[{}]", self.print(*object, Ctx::Element, seen), self.print(*index, Ctx::Top, seen))
            }
            TypeData::Object(kind) => match (kind, ty.symbol) {
                (ObjectKind::Anonymous { .. } | ObjectKind::Mapped { .. }, Some(sym)) => {
                    let kind = kind.clone();
                    self.print_nested(crate::generic::PrintIdentity::Symbol(sym), |c| c.print_object(t, &ty, &kind, ctx, seen))
                }
                (ObjectKind::Mapped { decl, .. }, None) => {
                    let kind = kind.clone();
                    self.print_nested(crate::generic::PrintIdentity::Mapped(*decl), |c| c.print_object(t, &ty, &kind, ctx, seen))
                }
                _ => self.print_object(t, &ty, kind, ctx, seen),
            },
        }
    }

    /// An enum member's type as `E.A`, or `E` where the member is the
    /// whole enum.
    fn print_enum_like(&mut self, t: TypeId, sym: SymbolId) -> String {
        let s = self.symbols.get(sym).clone();
        if !s.flags.intersects(SymbolFlags::ENUM_MEMBER) {
            return self.qualified_name(sym);
        }
        let Some(parent) = s.parent else { return s.name };
        let parent_name = self.qualified_name(parent);
        if self.get_declared_type_of_symbol(parent) == t {
            return parent_name;
        }
        if is_identifier_text(&s.name) {
            format!("{parent_name}.{}", s.name)
        } else {
            format!("(typeof {parent_name})[\"{}\"]", s.name)
        }
    }

    fn print_conditional(&mut self, t: TypeId, root: u32, check: TypeId, extends: TypeId, ctx: Ctx, seen: &mut Vec<TypeId>) -> String {
        let check_text = self.print(check, Ctx::Check, seen);
        self.generic.printing_infer.push(root);
        let extends_text = self.print(extends, Ctx::Check, seen);
        self.generic.printing_infer.pop();
        let true_type = self.true_type_from_conditional_type(t);
        let false_type = self.false_type_from_conditional_type(t);
        let s = format!("{check_text} extends {extends_text} ? {} : {}", self.print(true_type, Ctx::Top, seen), self.print(false_type, Ctx::Top, seen));
        if ctx == Ctx::Top { s } else { format!("({s})") }
    }

    /// `formatUnionTypes`: `true | false` as `boolean`, and `null` and
    /// `undefined` moved to the end.
    fn format_union_types(&mut self, types: &[TypeId]) -> Vec<TypeId> {
        let mut out = Vec::new();
        let mut flags = TypeFlags::NONE;
        let mut i = 0;
        while i < types.len() {
            let t = types[i];
            let f = self.flags(t);
            flags |= f;
            if !f.intersects(TypeFlags::NULLABLE) {
                // A run of all of `boolean`'s or an enum's members is written
                // as the type they make up.
                if f.intersects(TypeFlags::BOOLEAN_LITERAL | TypeFlags::ENUM_LIKE) {
                    let base = if f.intersects(TypeFlags::BOOLEAN_LITERAL) { self.boolean } else { self.base_type_of_enum_like_type(t) };
                    if self.flags(base).intersects(TypeFlags::UNION) {
                        let members = self.ty(base).types().to_vec();
                        let count = members.len();
                        if i + count <= types.len() && self.get_regular_type(types[i + count - 1]) == self.get_regular_type(members[count - 1]) {
                            out.push(base);
                            i += count;
                            continue;
                        }
                    }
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
            ObjectKind::Reference { target, .. } => {
                let args = self.type_arguments(t);
                if let TypeData::Object(ObjectKind::TupleTarget { element_flags, readonly, labels, .. }) = self.ty(*target).data.clone() {
                    let mut parts = Vec::new();
                    for (i, (a, f)) in args.iter().zip(&element_flags).enumerate() {
                        let label = labels.get(i).cloned().flatten();
                        let text = if f.intersects(ElementFlags::REST) {
                            format!("...{}[]", self.print(*a, Ctx::Element, seen))
                        } else if f.intersects(ElementFlags::VARIADIC) {
                            format!("...{}", self.print(*a, Ctx::Top, seen))
                        } else if f.intersects(ElementFlags::OPTIONAL) && label.is_none() {
                            // `parenthesizeTypeOfOptionalType`: `(A | B)?`.
                            self.print(*a, Ctx::Element, seen)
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
                self.generic.print_length += name.len();
                let params = self.interface_type_parameters(*target);
                let mut arity = params.len().min(args.len());
                // Arguments that are their parameters' defaults are left out
                // of the iterables that grew from one type parameter to
                // three, so their emit stays what it was.
                let iterable = ["Iterable", "IterableIterator", "AsyncIterable", "AsyncIterableIterator"].iter().any(|n| self.is_reference_to_global(t, n));
                if iterable {
                    while arity > 0 {
                        let Some(d) = self.default_of_type_parameter(params[arity - 1]) else { break };
                        if !self.is_type_identical_to(args[arity - 1], d) {
                            break;
                        }
                        arity -= 1;
                    }
                }
                if arity == 0 {
                    return name;
                }
                let text = self.print_type_list(&args[..arity], seen);
                format!("{name}<{text}>")
            }
            ObjectKind::Interface { local_type_parameters, .. } => {
                // A generic class or interface is a reference to itself over
                // its own type parameters.
                let name = ty.symbol.map(|s| self.qualified_name(s)).unwrap_or_default();
                if local_type_parameters.is_empty() {
                    return name;
                }
                let text: Vec<String> = local_type_parameters.clone().iter().map(|a| self.print(*a, Ctx::Top, seen)).collect();
                format!("{name}<{}>", text.join(", "))
            }
            ObjectKind::TupleTarget { .. } => ty.symbol.map(|s| self.qualified_name(s)).unwrap_or_default(),
            ObjectKind::Anonymous { .. } => {
                if let Some(s) = ty.symbol {
                    let sym = self.symbols.get(s);
                    if sym.flags.intersects(SymbolFlags::CLASS | SymbolFlags::ENUM | SymbolFlags::VALUE_MODULE) {
                        // A type query is written at type operator
                        // precedence, so an array of one is `(typeof E)[]`.
                        let q = format!("typeof {}", self.qualified_name_for(s, SymbolFlags::VALUE));
                        return if ctx == Ctx::Element { format!("({q})") } else { q };
                    }
                }
                if seen.contains(&t) {
                    return self.elided();
                }
                seen.push(t);
                let s = self.print_anonymous(t, ctx, seen);
                seen.pop();
                s
            }
            ObjectKind::EvolvingArray { element } => format!("{}[]", self.print(*element, Ctx::Element, seen)),
            ObjectKind::ReverseMapped { .. } => {
                if seen.contains(&t) {
                    return self.elided();
                }
                seen.push(t);
                let s = self.print_anonymous(t, ctx, seen);
                seen.pop();
                s
            }
            ObjectKind::Mapped { .. } => {
                if seen.contains(&t) {
                    return self.elided();
                }
                seen.push(t);
                let s = if self.is_generic_mapped_type(t) {
                    // A mapped type's parameter is named in a scope of its own.
                    let saved = self.generic.print_tp_names.clone();
                    let s = self.print_mapped(t, seen);
                    self.generic.print_tp_names = saved;
                    s
                } else {
                    self.print_anonymous(t, ctx, seen)
                };
                seen.pop();
                s
            }
        }
    }

    /// `mapToTypeNodes` over type arguments: one `any` once truncating.
    fn print_type_list(&mut self, list: &[TypeId], seen: &mut Vec<TypeId>) -> String {
        if self.truncating() {
            return self.elided();
        }
        let mut out = Vec::with_capacity(list.len());
        for (i, t) in list.iter().enumerate() {
            if self.truncating() && i + 3 < list.len() {
                out.push(self.elided());
                out.push(self.print(list[list.len() - 1], Ctx::Top, seen));
                break;
            }
            out.push(self.print(*t, Ctx::Top, seen));
        }
        out.join(", ")
    }

    /// `mapToTypeNodes` over a union's or an intersection's members: the
    /// first, an elision and the last once truncating.
    fn print_bare_list(&mut self, list: &[TypeId], ctx: Ctx, seen: &mut Vec<TypeId>) -> Vec<String> {
        if self.truncating() && list.len() > 2 {
            let first = self.print(list[0], ctx, seen);
            let middle = self.elided();
            let last = self.print(list[list.len() - 1], ctx, seen);
            return vec![first, middle, last];
        }
        let mut out = Vec::with_capacity(list.len());
        for (i, t) in list.iter().enumerate() {
            if self.truncating() && i + 3 < list.len() {
                out.push(self.elided());
                out.push(self.print(list[list.len() - 1], ctx, seen));
                break;
            }
            out.push(self.print(*t, ctx, seen));
        }
        out
    }

    fn print_anonymous(&mut self, t: TypeId, ctx: Ctx, seen: &mut Vec<TypeId>) -> String {
        if self.truncating() {
            return "{}".to_string();
        }
        let r = self.resolve_structured_type_members(t);
        if r.properties.is_empty() && r.index_infos.is_empty() {
            if r.call_signatures.len() == 1 && r.construct_signatures.is_empty() {
                let s = self.signature_to_string(r.call_signatures[0], true, seen);
                return if matches!(ctx, Ctx::Check | Ctx::Union | Ctx::Intersection | Ctx::Element) { format!("({s})") } else { s };
            }
            if r.construct_signatures.len() == 1 && r.call_signatures.is_empty() {
                let s = format!("new {}", self.signature_to_string(r.construct_signatures[0], true, seen));
                return if matches!(ctx, Ctx::Check | Ctx::Union | Ctx::Intersection | Ctx::Element) { format!("({s})") } else { s };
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
        let reverse_mapped = self.object_flags(t).intersects(ObjectFlags::REVERSE_MAPPED);
        for i in &r.index_infos {
            let key = self.print(i.key, Ctx::Top, seen);
            let value = if reverse_mapped { self.elided() } else { self.print(i.value, Ctx::Top, seen) };
            let ro = if i.readonly { "readonly " } else { "" };
            let name = i
                .declaration
                .and_then(|d| match self.kind(d) {
                    oxc_ast::AstKind::TSIndexSignature(s) => Some(s.parameter.name.to_string()),
                    _ => None,
                })
                .unwrap_or_else(|| "x".to_string());
            members.push(format!("{ro}[{name}: {key}]: {value};"));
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
        let name = match self.links.get(&p).and_then(|l| l.name_type).and_then(|n| self.ty(n).symbol.filter(|_| self.flags(n).intersects(TypeFlags::UNIQUE_ES_SYMBOL))) {
            Some(s) => format!("[{}]", self.symbol_access_name(s)),
            None => property_name_text(&sym.name),
        };
        self.generic.print_length += name.len() + 2;
        if sym.flags.intersects(SymbolFlags::METHOD) {
            let t = self.get_type_of_symbol(p);
            let r = self.resolve_structured_type_members(t);
            if !r.call_signatures.is_empty() {
                let sigs: Vec<String> =
                    r.call_signatures.iter().map(|s| format!("{name}{q}{};", self.signature_to_string(*s, false, seen))).collect();
                return sigs.join(" ");
            }
        }
        let ro = if self.is_readonly_symbol(p) { "readonly " } else { "" };
        if self.should_use_placeholder_for_property(p) {
            let any = self.elided();
            return format!("{ro}{name}{q}: {any};");
        }
        if let Some(text) = self.reused_declaration_type(p) {
            return format!("{ro}{name}{q}: {text};");
        }
        let mut t = self.get_type_of_symbol(p);
        // The `undefined` an optional property adds is left out where the
        // property has a declaration whose written type is reused; one with
        // none, a pattern's implied property, prints all of its type.
        if optional && !sym.declarations.is_empty() {
            t = self.remove_undefined(t);
        }
        let reverse_mapped = sym.check_flags.intersects(CheckFlags::REVERSE_MAPPED);
        if reverse_mapped {
            self.generic.reverse_mapped_stack.push(p);
        }
        let text = self.print(t, Ctx::Top, seen);
        if reverse_mapped {
            self.generic.reverse_mapped_stack.pop();
        }
        format!("{ro}{name}{q}: {text};")
    }

    /// `shouldUsePlaceholderForProperty`: a reverse mapped property already
    /// being printed, one nested in a mapping over a type that is not
    /// anonymous, or one deep in properties from the same mapped type.
    fn should_use_placeholder_for_property(&mut self, p: SymbolId) -> bool {
        if !self.symbols.get(p).check_flags.intersects(CheckFlags::REVERSE_MAPPED) {
            return false;
        }
        let stack = &self.generic.reverse_mapped_stack;
        if stack.contains(&p) {
            return true;
        }
        if let Some(last) = stack.last()
            && let Some((property, _, _)) = self.links.get(last).and_then(|l| l.reverse_mapped)
            && !self.object_flags(property).intersects(ObjectFlags::ANONYMOUS)
        {
            return true;
        }
        if stack.len() < MAX_REVERSE_MAPPED_NESTING_INSPECTION_DEPTH {
            return false;
        }
        let Some((_, mapped, _)) = self.links.get(&p).and_then(|l| l.reverse_mapped) else { return false };
        let Some(mapped_symbol) = self.ty(mapped).symbol else { return false };
        stack.iter().rev().take(MAX_REVERSE_MAPPED_NESTING_INSPECTION_DEPTH + 1).any(|prop| {
            self.links.get(prop).and_then(|l| l.reverse_mapped).is_some_and(|(_, m, _)| self.ty(m).symbol == Some(mapped_symbol))
        })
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
        // `enterNewScope`: names a signature gives its type parameters are
        // seen by what it contains and forgotten by its siblings.
        let saved = self.generic.print_tp_names.clone();
        let sig = self.signature(s).clone();
        let mut fake: Vec<(String, SymbolId)> = sig.parameters.iter().map(|p| (self.symbols.get(*p).name.clone(), *p)).collect();
        for tp in &sig.type_parameters {
            if let Some(sym) = self.ty(*tp).symbol {
                fake.push((self.symbols.get(sym).name.clone(), sym));
            }
        }
        self.generic.print_fake_scopes.push(fake);
        let saved_mapper = self.generic.print_mapper;
        if sig.mapper.is_some() {
            self.generic.print_mapper = sig.mapper;
        }
        let out = self.signature_to_string_in_scope(s, arrow, seen);
        self.generic.print_mapper = saved_mapper;
        self.generic.print_fake_scopes.pop();
        self.generic.print_tp_names = saved;
        out
    }

    /// `getExpandedParameters`: a rest parameter of a tuple type written as
    /// the parameters its elements are, named by their labels, and nothing
    /// where a variable element would land before the last.
    fn expanded_rest_parameters(&mut self, s: SignatureId) -> Option<Vec<(String, TypeId, bool, bool)>> {
        let sig = self.signature(s).clone();
        if !sig.has_rest {
            return None;
        }
        let rest_symbol = *sig.parameters.last()?;
        let rest_type = self.get_type_of_symbol(rest_symbol);
        let info = self.tuple_info(rest_type)?;
        let elements = self.element_types(rest_type);
        let labels = match self.reference_target(rest_type).map(|t| &self.ty(t).data) {
            Some(TypeData::Object(ObjectKind::TupleTarget { labels, .. })) => labels.clone(),
            _ => Vec::new(),
        };
        let mut names: Vec<String> = (0..elements.len())
            .map(|i| match labels.get(i).cloned().flatten() {
                Some(l) => l,
                None => self.tuple_element_label_from_rest(rest_symbol, i, info.element_flags[i]),
            })
            .collect();
        // `getUniqAssociatedNamesFromTupleType`.
        let mut unique = rustc_hash::FxHashSet::default();
        let mut duplicates = Vec::new();
        for (i, n) in names.iter().enumerate() {
            if !unique.insert(n.clone()) {
                duplicates.push(i);
            }
        }
        let mut counters: rustc_hash::FxHashMap<String, usize> = rustc_hash::FxHashMap::default();
        for i in duplicates {
            let base = names[i].clone();
            let mut counter = counters.get(&base).copied().unwrap_or(1);
            let name = loop {
                let candidate = format!("{base}_{counter}");
                if unique.insert(candidate.clone()) {
                    break candidate;
                }
                counter += 1;
            };
            names[i] = name.clone();
            counters.insert(name, counter + 1);
        }
        let mut out = Vec::new();
        for (i, e) in elements.into_iter().enumerate() {
            let flags = info.element_flags[i];
            let variable = flags.intersects(ElementFlags::VARIABLE);
            if variable && i + 1 != info.element_flags.len() {
                return None;
            }
            let t = if flags.intersects(ElementFlags::REST) { self.create_array_type(e, false) } else { e };
            out.push((names[i].clone(), t, variable, !variable && flags.intersects(ElementFlags::OPTIONAL)));
        }
        Some(out)
    }

    /// `getTupleElementLabel` without a labeled declaration: from the rest
    /// parameter's own name or pattern, else `name_index`.
    fn tuple_element_label_from_rest(&self, rest: SymbolId, index: usize, flags: ElementFlags) -> String {
        let sym = self.symbols.get(rest);
        if let Some(d) = sym.value_declaration
            && let oxc_ast::AstKind::FormalParameterRest(r) = self.kind(d)
        {
            return label_from_binding(&r.rest.argument, true, index, flags);
        }
        format!("{}_{index}", sym.name)
    }

    /// `serializeTypeForDeclaration` reusing a symbol's written annotation.
    fn reused_declaration_type(&mut self, s: SymbolId) -> Option<String> {
        self.generic.print_enclosing?;
        let d = self.symbols.get(s).value_declaration?;
        let (annotation, optional) = self.declaration_annotation(d)?;
        let t = self.get_type_of_symbol(s);
        self.reused_annotation_text(d.file, annotation, t, optional)
    }

    /// `serializeReturnTypeForSignature` reusing the written return type of
    /// a signature that is its declaration's own.
    fn reused_return_type(&mut self, s: SignatureId) -> Option<String> {
        self.generic.print_enclosing?;
        let sig = self.signature(s).clone();
        if sig.mapper.is_some() || sig.target.is_some() {
            return None;
        }
        let d = sig.declaration?;
        let annotation = self.declaration_return_annotation(d)?;
        if let oxc_ast::ast::TSType::TSTypePredicate(_) = annotation {
            return Some(self.type_node_text(d.file, annotation));
        }
        let r = self.return_type_of_signature(s);
        self.reused_annotation_text(d.file, annotation, r, false)
    }

    /// `typeParameterToName` with `GenerateNamesForShadowedTypeParams`: a
    /// type parameter's name, suffixed `_1`, `_2`... where the text is
    /// already taken in this scope or names another type parameter where
    /// the type is printed.
    pub(crate) fn type_parameter_name(&mut self, tp: TypeId) -> String {
        if let Some(n) = self.generic.print_tp_names.by_type.get(&tp) {
            return n.clone();
        }
        let raw = self.ty(tp).symbol.map(|s| self.symbols.get(s).name.clone()).unwrap_or_else(|| "T".into());
        let mut i = self.generic.print_tp_names.next_count.get(&raw).copied().unwrap_or(0);
        let mut text = raw.clone();
        while self.generic.print_tp_names.texts.contains(&text) || self.type_parameter_shadows_other_in_scope(&text, tp) {
            i += 1;
            text = format!("{raw}_{i}");
        }
        let names = &mut self.generic.print_tp_names;
        names.next_count.insert(raw, i);
        names.by_type.insert(tp, text.clone());
        names.texts.insert(text.clone());
        text
    }

    fn signature_to_string_in_scope(&mut self, s: SignatureId, arrow: bool, seen: &mut Vec<TypeId>) -> String {
        let sig = self.signature(s).clone();
        let mut out = String::new();
        if !sig.type_parameters.is_empty() {
            let tps: Vec<String> = sig.type_parameters.iter().map(|tp| self.type_parameter_to_string(*tp, seen)).collect();
            let _ = write!(out, "<{}>", tps.join(", "));
        }
        let mut params = Vec::new();
        if let Some(this) = sig.this_parameter {
            let t = self.get_type_of_symbol(this);
            params.push(format!("this: {}", self.print(t, Ctx::Top, seen)));
        }
        let n = sig.parameters.len();
        let expanded = self.expanded_rest_parameters(s);
        let fixed = if expanded.is_some() { n - 1 } else { n };
        for (i, p) in sig.parameters.iter().take(fixed).enumerate() {
            let name = self.parameter_name_for_printing(*p);
            self.generic.print_length += name.len() + 2;
            let rest = sig.has_rest && i + 1 == n;
            let optional = !rest && i >= sig.min_argument_count;
            let text = match self.reused_declaration_type(*p) {
                Some(text) => text,
                None => {
                    let t = self.parameter_type_for_printing(*p);
                    self.print(t, Ctx::Top, seen)
                }
            };
            params.push(if rest {
                format!("...{name}: {text}")
            } else if optional {
                format!("{name}?: {text}")
            } else {
                format!("{name}: {text}")
            });
        }
        for (name, t, rest, optional) in expanded.unwrap_or_default() {
            self.generic.print_length += name.len() + 2;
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
        let ret = match self.reused_return_type(s) {
            Some(text) => text,
            None => match self.get_type_predicate_of_signature(s) {
                Some(p) => self.type_predicate_to_string(&p, seen),
                None => {
                    let r = self.return_type_of_signature(s);
                    self.print(r, Ctx::Top, seen)
                }
            },
        };
        if arrow {
            let _ = write!(out, " => {ret}");
        } else {
            let _ = write!(out, ": {ret}");
        }
        out
    }

    /// A parameter's name as the node builder writes it: a destructured
    /// one is its pattern with the initializers left out.
    fn parameter_name_for_printing(&self, p: SymbolId) -> String {
        let sym = self.symbols.get(p);
        if let Some(d) = sym.value_declaration {
            match self.kind(d) {
                oxc_ast::AstKind::FormalParameter(fp) if fp.pattern.get_binding_identifier().is_none() => return binding_pattern_text(&fp.pattern),
                oxc_ast::AstKind::FormalParameterRest(r) if r.rest.argument.get_binding_identifier().is_none() => {
                    return binding_pattern_text(&r.rest.argument);
                }
                _ => {}
            }
        }
        sym.name.clone()
    }

    /// `serializeTypeForDeclaration` for a parameter: the type its
    /// annotation says where the symbol's type is still that, which keeps
    /// the alias it was written with and leaves out the `undefined` an
    /// optional parameter adds; the symbol's own type otherwise.
    fn parameter_type_for_printing(&mut self, p: SymbolId) -> TypeId {
        let actual = self.get_type_of_symbol(p);
        let Some(d) = self.symbols.get(p).value_declaration else { return actual };
        let (annotation, optional) = match self.kind(d) {
            oxc_ast::AstKind::FormalParameter(fp) => (fp.type_annotation.as_deref(), fp.optional),
            oxc_ast::AstKind::FormalParameterRest(r) => (r.type_annotation.as_deref(), false),
            _ => (None, false),
        };
        let Some(annotation) = annotation else { return actual };
        let written = self.get_type_from_type_node(d.file, &annotation.type_annotation);
        if actual == written || (optional && actual == self.get_optional_type(written)) {
            return written;
        }
        actual
    }

    /// `typeParameterToDeclaration`: the name, its constraint and its
    /// default.
    fn type_parameter_to_string(&mut self, tp: TypeId, seen: &mut Vec<TypeId>) -> String {
        let mut out = self.type_parameter_name(tp);
        if let Some(c) = self.constraint_of_type_parameter(tp) {
            let reused = self.constraint_declaration(tp).and_then(|(f, node)| self.reused_type_node_text(f, node, c));
            let text = match reused {
                Some(text) => text,
                None => self.print(c, Ctx::Top, seen),
            };
            let _ = write!(out, " extends {text}");
        }
        if let Some(d) = self.default_of_type_parameter(tp) {
            let _ = write!(out, " = {}", self.print(d, Ctx::Top, seen));
        }
        out
    }

    /// `typePredicateToTypePredicateNode`.
    fn type_predicate_to_string(&mut self, p: &crate::flow::TypePredicate, seen: &mut Vec<TypeId>) -> String {
        use crate::flow::PredicateKind as K;
        let asserts = if matches!(p.kind, K::AssertsIdentifier | K::AssertsThis) { "asserts " } else { "" };
        let name = match p.kind {
            K::Identifier | K::AssertsIdentifier => p.parameter_name.clone().unwrap_or_default(),
            K::This | K::AssertsThis => "this".to_string(),
        };
        match p.ty {
            Some(t) => format!("{asserts}{name} is {}", self.print(t, Ctx::Top, seen)),
            None => format!("{asserts}{name}"),
        }
    }

    /// `getReturnTypeOfSignature`.
    pub fn return_type_of_signature(&mut self, s: SignatureId) -> TypeId {
        if let Some(r) = self.signature(s).resolved_return {
            return r;
        }
        let sig = self.signature(s).clone();
        if !self.push_resolution(crate::checker::Resolving::Return(s)) {
            return self.error;
        }
        let mut t = match (sig.target, sig.mapper, &sig.composite) {
            (Some(target), Some(m), _) => {
                let base = self.return_type_of_signature(target);
                self.instantiate_type(base, Some(m))
            }
            (_, mapper, Some((is_union, list))) => {
                let returns: Vec<TypeId> = list.iter().map(|x| self.return_type_of_signature(*x)).collect();
                let combined = if *is_union {
                    self.get_union_type_ex(&returns, crate::checker::UnionReduction::Subtype, None, None)
                } else {
                    self.get_intersection_type(&returns, None)
                };
                self.instantiate_type(combined, mapper)
            }
            _ => match sig.declaration.and_then(|d| self.declaration_return_annotation(d).map(|a| (d.file, a))) {
                Some((f, a)) => self.get_type_from_type_node(f, a),
                None => self.inferred_return_type(s),
            },
        };
        if !self.pop_resolution() {
            t = self.any;
        }
        *self.signatures[s.0 as usize].resolved_return.get_or_insert(t)
    }
}

fn escape_template(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '`' => out.push_str("\\`"),
            '$' => out.push_str("\\$"),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c => out.push(c),
        }
    }
    out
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
impl Checker<'_> {
    /// How a symbol is reached from where types are printed: a member of an
    /// interface through the variable of that interface's type, as
    /// `Symbol.iterator`, a namespace's or a class's member through it.
    fn symbol_access_name(&mut self, s: SymbolId) -> String {
        let sym = self.symbols.get(s).clone();
        let Some(parent) = sym.parent else { return sym.name };
        let parent_flags = self.symbols.get(parent).flags;
        if parent_flags.intersects(SymbolFlags::INTERFACE) {
            let declared = self.get_declared_type_of_symbol(parent);
            let globals: Vec<(String, SymbolId)> = self.symbols.globals.iter().map(|(n, g)| (n.clone(), *g)).collect();
            for (name, g) in globals {
                if self.symbols.get(g).flags.intersects(SymbolFlags::VARIABLE) && self.get_type_of_symbol(g) == declared {
                    return format!("{name}.{}", sym.name);
                }
            }
            return sym.name;
        }
        if parent_flags.intersects(SymbolFlags::CLASS | SymbolFlags::VALUE_MODULE | SymbolFlags::ENUM) {
            return format!("{}.{}", self.symbol_access_name(parent), sym.name);
        }
        sym.name
    }
}

fn property_name_text(name: &str) -> String {
    let ident = is_identifier_text(name);
    // `createPropertyNameNodeForIdentifierOrLiteral`: a numeric literal
    // name that is not negative prints bare.
    let numeric = crate::properties::is_numeric_literal_name(name) && crate::jsnum::string_to_number(name) >= 0.0;
    if ident || numeric { name.to_string() } else { format!("\"{name}\"") }
}

/// `isIdentifierText`.
fn is_identifier_text(name: &str) -> bool {
    name.chars().next().is_some_and(|c| c.is_alphabetic() || c == '_' || c == '$') && name.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '$')
}

/// A binding pattern as `cloneBindingName` writes it, initializers elided.
fn binding_pattern_text(p: &oxc_ast::ast::BindingPattern<'_>) -> String {
    use oxc_ast::ast::BindingPattern as B;
    match p {
        B::BindingIdentifier(id) => id.name.to_string(),
        B::AssignmentPattern(a) => binding_pattern_text(&a.left),
        B::ObjectPattern(o) => {
            let mut parts: Vec<String> = o
                .properties
                .iter()
                .map(|prop| {
                    let value = binding_pattern_text(&prop.value);
                    if prop.shorthand {
                        value
                    } else if prop.computed {
                        let key = match &prop.key {
                            oxc_ast::ast::PropertyKey::StringLiteral(s) => format!("\"{}\"", s.value),
                            oxc_ast::ast::PropertyKey::NumericLiteral(n) => crate::binder::number_name(n.value),
                            oxc_ast::ast::PropertyKey::Identifier(i) => i.name.to_string(),
                            other => crate::binder::property_key_name(other).unwrap_or_default(),
                        };
                        format!("[{key}]: {value}")
                    } else {
                        let key = match &prop.key {
                            oxc_ast::ast::PropertyKey::StaticIdentifier(i) => i.name.to_string(),
                            oxc_ast::ast::PropertyKey::StringLiteral(s) => format!("\"{}\"", s.value),
                            oxc_ast::ast::PropertyKey::NumericLiteral(n) => crate::binder::number_name(n.value),
                            other => match crate::binder::property_key_name(other) {
                                Some(n) => format!("[{n}]"),
                                None => "[]".to_string(),
                            },
                        };
                        format!("{key}: {value}")
                    }
                })
                .collect();
            if let Some(r) = &o.rest {
                parts.push(format!("...{}", binding_pattern_text(&r.argument)));
            }
            if parts.is_empty() { "{}".to_string() } else { format!("{{ {} }}", parts.join(", ")) }
        }
        B::ArrayPattern(a) => {
            let mut parts: Vec<String> = a.elements.iter().map(|e| e.as_ref().map(binding_pattern_text).unwrap_or_default()).collect();
            if let Some(r) = &a.rest {
                parts.push(format!("...{}", binding_pattern_text(&r.argument)));
            }
            format!("[{}]", parts.join(", "))
        }
    }
}

/// `MAX_REVERSE_MAPPED_NESTING_INSPECTION_DEPTH`.
const MAX_REVERSE_MAPPED_NESTING_INSPECTION_DEPTH: usize = 3;

/// `noTruncationMaximumTruncationLength`.
const NO_TRUNCATION_MAXIMUM_LENGTH: usize = 1_000_000;

/// `getTupleElementLabelFromBindingElement`.
fn label_from_binding(p: &oxc_ast::ast::BindingPattern<'_>, dot_dot_dot: bool, index: usize, flags: ElementFlags) -> String {
    use oxc_ast::ast::BindingPattern as B;
    match p {
        B::BindingIdentifier(id) => {
            let name = id.name.to_string();
            if dot_dot_dot {
                if flags.intersects(ElementFlags::VARIABLE) { name } else { format!("{name}_{index}") }
            } else if flags.intersects(ElementFlags::FIXED) {
                name
            } else {
                format!("{name}_n")
            }
        }
        B::ArrayPattern(a) if dot_dot_dot => {
            let count = a.elements.len();
            if index < count {
                if let Some(Some(e)) = a.elements.get(index) {
                    return label_from_binding(e, false, index, flags);
                }
            } else if let Some(rest) = &a.rest {
                return label_from_binding(&rest.argument, true, index - count, flags);
            }
            format!("arg_{index}")
        }
        B::AssignmentPattern(ap) => label_from_binding(&ap.left, dot_dot_dot, index, flags),
        _ => format!("arg_{index}"),
    }
}
