//! Reusing a written type annotation when printing a type, as tsc's node
//! builder does through its pseudochecker: where a declaration's
//! annotation is the type being printed, the annotation is written back as
//! the source has it (`Array<T>`, `'a' | 'b'`, `typeof x`) rather than
//! built from the type, its names rewritten only where they no longer
//! reach what they named from where the type is shown.

use oxc_ast::AstKind;
use oxc_ast::ast::*;
use oxc_span::GetSpan;

use crate::checker::Checker;
use crate::generic::PrintTypeParameterNames;
use crate::symbol::{Decl, FileId, SymbolFlags};
use crate::types::*;

/// `TypePrecedence`, lowest first.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Prec {
    Conditional,
    Function,
    Union,
    Intersection,
    TypeOperator,
    Postfix,
    NonArray,
}

impl<'a> Checker<'a> {
    /// `pseudoTypeEquivalentToType` for a written annotation: whether the
    /// type is the annotation's, `undefined` aside for an optional
    /// declaration.
    pub(crate) fn annotation_is_type(&mut self, f: FileId, annotation: &'a TSType<'a>, t: TypeId, optional: bool) -> bool {
        if self.is_error_type(t) {
            return true;
        }
        let written = self.get_type_from_type_node(f, annotation);
        if written == t {
            return true;
        }
        if optional {
            let stripped = self.get_type_with_facts(t, crate::facts::TypeFacts::NE_UNDEFINED);
            if stripped == written {
                return true;
            }
            if self.flags(written).intersects(TypeFlags::UNION)
                && self.flags(stripped).intersects(TypeFlags::UNION)
                && self.is_type_identical_to(written, stripped)
            {
                return true;
            }
        }
        if self.get_regular_type_of_literal_type(written) == self.get_regular_type_of_literal_type(t) {
            return true;
        }
        self.flags(written).intersects(TypeFlags::UNION) && self.flags(t).intersects(TypeFlags::UNION) && self.is_type_identical_to(written, t)
    }

    /// The annotation written back, or nothing where it cannot be reused.
    pub(crate) fn reused_annotation_text(&mut self, f: FileId, annotation: &'a TSType<'a>, t: TypeId, optional: bool) -> Option<String> {
        self.generic.print_enclosing?;
        if !self.annotation_is_type(f, annotation, t, optional) {
            return None;
        }
        let saved = std::mem::replace(&mut self.generic.reuse_failed, false);
        let text = self.type_node_text(f, annotation);
        let failed = std::mem::replace(&mut self.generic.reuse_failed, saved);
        (!failed).then_some(text)
    }

    /// `typeToTypeNodeHelperWithPossibleReusableTypeNode`: a node written
    /// back where it is the type printed, under the mapper of the signature
    /// being printed.
    pub(crate) fn reused_type_node_text(&mut self, f: FileId, node: &'a TSType<'a>, t: TypeId) -> Option<String> {
        self.generic.print_enclosing?;
        let mut written = self.get_type_from_type_node(f, node);
        if let Some(m) = self.generic.print_mapper {
            written = self.instantiate_type(written, Some(m));
        }
        if written != t {
            return None;
        }
        let saved = std::mem::replace(&mut self.generic.reuse_failed, false);
        let text = self.type_node_text(f, node);
        let failed = std::mem::replace(&mut self.generic.reuse_failed, saved);
        (!failed).then_some(text)
    }

    /// `getConstraintDeclaration`.
    pub(crate) fn constraint_declaration(&self, tp: TypeId) -> Option<(FileId, &'a TSType<'a>)> {
        let s = self.ty(tp).symbol?;
        self.symbols.get(s).declarations.iter().find_map(|d| match self.kind(*d) {
            AstKind::TSTypeParameter(p) => p.constraint.as_ref().map(|c| (d.file, c)),
            _ => None,
        })
    }

    /// A type node printed as tsc's emitter prints a reused one, on one line.
    pub(crate) fn type_node_text(&mut self, f: FileId, t: &'a TSType<'a>) -> String {
        let mut out = String::new();
        self.emit_type(f, t, Prec::Conditional, &mut out);
        out
    }

    fn source_text(&self, f: FileId, span: oxc_span::Span) -> &'a str {
        let text: &'a str = self.files[f as usize].program.source_text;
        &text[span.start as usize..span.end as usize]
    }

    fn emit_type(&mut self, f: FileId, t: &'a TSType<'a>, prec: Prec, out: &mut String) {
        let own = type_node_precedence(t);
        let parens = own < prec;
        if parens {
            out.push('(');
        }
        self.emit_type_inner(f, t, out);
        if parens {
            out.push(')');
        }
    }

    fn emit_type_inner(&mut self, f: FileId, t: &'a TSType<'a>, out: &mut String) {
        match t {
            TSType::TSAnyKeyword(_) => out.push_str("any"),
            TSType::TSBigIntKeyword(_) => out.push_str("bigint"),
            TSType::TSBooleanKeyword(_) => out.push_str("boolean"),
            TSType::TSIntrinsicKeyword(_) => out.push_str("intrinsic"),
            TSType::TSNeverKeyword(_) => out.push_str("never"),
            TSType::TSNullKeyword(_) => out.push_str("null"),
            TSType::TSNumberKeyword(_) => out.push_str("number"),
            TSType::TSObjectKeyword(_) => out.push_str("object"),
            TSType::TSStringKeyword(_) => out.push_str("string"),
            TSType::TSSymbolKeyword(_) => out.push_str("symbol"),
            TSType::TSUndefinedKeyword(_) => out.push_str("undefined"),
            TSType::TSUnknownKeyword(_) => out.push_str("unknown"),
            TSType::TSVoidKeyword(_) => out.push_str("void"),
            TSType::TSThisType(_) => out.push_str("this"),
            TSType::TSArrayType(a) => {
                self.emit_postfix_operand(f, &a.element_type, out);
                out.push_str("[]");
            }
            TSType::TSIndexedAccessType(i) => {
                self.emit_postfix_operand(f, &i.object_type, out);
                out.push('[');
                self.emit_type(f, &i.index_type, Prec::Conditional, out);
                out.push(']');
            }
            TSType::TSConditionalType(c) => {
                self.emit_type(f, &c.check_type, Prec::Union, out);
                out.push_str(" extends ");
                let mut infers = Vec::new();
                crate::conditional::collect_infer_types(&c.extends_type, &mut infers);
                let names: Vec<&'a BindingIdentifier<'a>> = infers.iter().map(|p| &p.name).collect();
                let scope = self.enter_reuse_scope(f, &names, None);
                self.emit_type(f, &c.extends_type, Prec::Function, out);
                out.push_str(" ? ");
                self.emit_type(f, &c.true_type, Prec::Conditional, out);
                self.exit_reuse_scope(scope);
                out.push_str(" : ");
                self.emit_type(f, &c.false_type, Prec::Conditional, out);
            }
            TSType::TSFunctionType(ft) => {
                let scope = self.enter_signature_scope(f, ft.type_parameters.as_deref(), &ft.params);
                self.emit_type_parameters(f, ft.type_parameters.as_deref(), out);
                self.emit_parameters(f, ft.this_param.as_deref(), &ft.params, out);
                out.push_str(" => ");
                self.emit_type(f, &ft.return_type.type_annotation, Prec::Conditional, out);
                self.exit_reuse_scope(scope);
            }
            TSType::TSConstructorType(ct) => {
                if ct.r#abstract {
                    out.push_str("abstract ");
                }
                out.push_str("new ");
                let scope = self.enter_signature_scope(f, ct.type_parameters.as_deref(), &ct.params);
                self.emit_type_parameters(f, ct.type_parameters.as_deref(), out);
                self.emit_parameters(f, None, &ct.params, out);
                out.push_str(" => ");
                self.emit_type(f, &ct.return_type.type_annotation, Prec::Conditional, out);
                self.exit_reuse_scope(scope);
            }
            TSType::TSTemplateLiteralType(tl) => {
                out.push('`');
                for (k, q) in tl.quasis.iter().enumerate() {
                    out.push_str(q.value.raw.as_str());
                    if let Some(t) = tl.types.get(k) {
                        out.push_str("${");
                        self.emit_type(f, t, Prec::Conditional, out);
                        out.push('}');
                    }
                }
                out.push('`');
            }
            TSType::TSImportType(_) | TSType::TSLiteralType(_) => {
                out.push_str(self.source_text(f, t.span()));
            }
            TSType::TSInferType(i) => {
                out.push_str("infer ");
                let name = self.declared_type_parameter_name(f, &i.type_parameter.name);
                out.push_str(&name);
                if let Some(c) = &i.type_parameter.constraint {
                    out.push_str(" extends ");
                    self.emit_type(f, c, Prec::Conditional, out);
                }
            }
            TSType::TSIntersectionType(i) => {
                for (k, m) in i.types.iter().enumerate() {
                    if k > 0 {
                        out.push_str(" & ");
                    }
                    self.emit_type(f, m, Prec::TypeOperator, out);
                }
            }
            TSType::TSUnionType(u) => {
                for (k, m) in u.types.iter().enumerate() {
                    if k > 0 {
                        out.push_str(" | ");
                    }
                    self.emit_type(f, m, Prec::TypeOperator, out);
                }
            }
            TSType::TSMappedType(m) => {
                let scope = self.enter_reuse_scope(f, &[&m.key], None);
                self.emit_mapped_type(f, m, out);
                self.exit_reuse_scope(scope);
            }
            TSType::TSNamedTupleMember(n) => self.emit_named_tuple_member(f, n, out),
            TSType::TSTupleType(tt) => {
                out.push('[');
                for (k, e) in tt.element_types.iter().enumerate() {
                    if k > 0 {
                        out.push_str(", ");
                    }
                    self.emit_tuple_element(f, e, out);
                }
                out.push(']');
            }
            TSType::TSTypeLiteral(l) => {
                if l.members.is_empty() {
                    out.push_str("{}");
                    return;
                }
                out.push_str("{ ");
                for m in &l.members {
                    self.emit_signature_member(f, m, out);
                    out.push(' ');
                }
                out.push('}');
            }
            TSType::TSTypeOperatorType(o) => {
                out.push_str(match o.operator {
                    TSTypeOperatorOperator::Keyof => "keyof ",
                    TSTypeOperatorOperator::Unique => "unique ",
                    TSTypeOperatorOperator::Readonly => "readonly ",
                });
                let p = if o.operator == TSTypeOperatorOperator::Readonly { Prec::Postfix } else { Prec::TypeOperator };
                self.emit_type(f, &o.type_annotation, p, out);
            }
            TSType::TSTypePredicate(p) => {
                if p.asserts {
                    out.push_str("asserts ");
                }
                match &p.parameter_name {
                    TSTypePredicateName::Identifier(id) => out.push_str(id.name.as_str()),
                    TSTypePredicateName::This(_) => out.push_str("this"),
                }
                if let Some(a) = &p.type_annotation {
                    out.push_str(" is ");
                    self.emit_type(f, &a.type_annotation, Prec::Conditional, out);
                }
            }
            TSType::TSTypeQuery(q) => {
                out.push_str("typeof ");
                match &q.expr_name {
                    TSTypeQueryExprName::TSImportType(i) => out.push_str(self.source_text(f, i.span)),
                    other => {
                        let Some(name) = other.as_ts_type_name() else { return };
                        let text = self.reused_entity_name(f, name, SymbolFlags::VALUE, SymbolFlags::VALUE);
                        out.push_str(&text);
                    }
                }
                if let Some(a) = &q.type_arguments {
                    self.emit_type_arguments(f, a, out);
                }
            }
            TSType::TSTypeReference(r) => {
                let name = self.reused_type_name(f, &r.type_name);
                out.push_str(&name);
                if let Some(a) = &r.type_arguments {
                    self.emit_type_arguments(f, a, out);
                }
            }
            TSType::TSParenthesizedType(p) => {
                out.push('(');
                self.emit_type(f, &p.type_annotation, Prec::Conditional, out);
                out.push(')');
            }
            _ => out.push_str(self.source_text(f, t.span())),
        }
    }

    fn emit_mapped_type(&mut self, f: FileId, m: &'a TSMappedType<'a>, out: &mut String) {
        out.push_str("{ ");
        match m.readonly {
            Some(TSMappedTypeModifierOperator::True) => out.push_str("readonly "),
            Some(TSMappedTypeModifierOperator::Plus) => out.push_str("+readonly "),
            Some(TSMappedTypeModifierOperator::Minus) => out.push_str("-readonly "),
            None => {}
        }
        out.push('[');
        let key = self.declared_type_parameter_name(f, &m.key);
        out.push_str(&key);
        out.push_str(" in ");
        self.emit_type(f, &m.constraint, Prec::Conditional, out);
        if let Some(n) = &m.name_type {
            out.push_str(" as ");
            self.emit_type(f, n, Prec::Conditional, out);
        }
        out.push(']');
        match m.optional {
            Some(TSMappedTypeModifierOperator::True) => out.push('?'),
            Some(TSMappedTypeModifierOperator::Plus) => out.push_str("+?"),
            Some(TSMappedTypeModifierOperator::Minus) => out.push_str("-?"),
            None => {}
        }
        out.push_str(": ");
        match &m.type_annotation {
            Some(a) => self.emit_type(f, a, Prec::Conditional, out),
            None => out.push_str("any"),
        }
        out.push_str("; }");
    }

    /// A type parameter a reused node declares, under the name the printer
    /// gives it, as `trackExistingEntityName` names one.
    fn declared_type_parameter_name(&mut self, f: FileId, name: &'a BindingIdentifier<'a>) -> String {
        match self.binding_symbol(f, name) {
            Some(s) => {
                let tp = self.get_declared_type_of_symbol(s);
                self.type_parameter_name(tp)
            }
            None => name.name.to_string(),
        }
    }

    /// A member signature's return type, `any` where none is written.
    fn emit_member_return(&mut self, f: FileId, r: Option<&'a TSTypeAnnotation<'a>>, out: &mut String) {
        out.push_str(": ");
        match r {
            Some(r) => self.emit_type(f, &r.type_annotation, Prec::Conditional, out),
            None => out.push_str("any"),
        }
    }

    fn enter_signature_scope(
        &mut self,
        f: FileId,
        tps: Option<&'a TSTypeParameterDeclaration<'a>>,
        params: &'a FormalParameters<'a>,
    ) -> PrintTypeParameterNames {
        let names: Vec<&'a BindingIdentifier<'a>> = tps.map(|t| t.params.iter().map(|p| &p.name).collect()).unwrap_or_default();
        self.enter_reuse_scope(f, &names, Some(params))
    }

    /// `enterNewScope` for a node inside a reused annotation: names given
    /// within it are forgotten by its siblings, and its parameters and type
    /// parameters shadow what the enclosing scope has under their names.
    fn enter_reuse_scope(&mut self, f: FileId, tps: &[&'a BindingIdentifier<'a>], params: Option<&'a FormalParameters<'a>>) -> PrintTypeParameterNames {
        let saved = self.generic.print_tp_names.clone();
        let mut fake = Vec::new();
        if let Some(params) = params {
            let ids = params.items.iter().filter_map(|p| p.pattern.get_binding_identifier());
            let rest = params.rest.as_ref().and_then(|r| r.rest.argument.get_binding_identifier());
            for id in ids.chain(rest) {
                if let Some(s) = self.binding_symbol(f, id) {
                    fake.push((id.name.to_string(), s));
                }
            }
        }
        for name in tps {
            if let Some(s) = self.binding_symbol(f, name) {
                let tp = self.get_declared_type_of_symbol(s);
                let text = self.type_parameter_name(tp);
                fake.push((text, s));
            }
        }
        self.generic.print_fake_scopes.push(fake);
        saved
    }

    fn exit_reuse_scope(&mut self, saved: PrintTypeParameterNames) {
        self.generic.print_fake_scopes.pop();
        self.generic.print_tp_names = saved;
    }

    /// `emitPostfixTypeOperand`: a written `typeof X` keeps no parentheses.
    fn emit_postfix_operand(&mut self, f: FileId, t: &'a TSType<'a>, out: &mut String) {
        let p = if matches!(t, TSType::TSTypeQuery(_)) { Prec::TypeOperator } else { Prec::Postfix };
        self.emit_type(f, t, p, out);
    }

    fn emit_type_arguments(&mut self, f: FileId, a: &'a TSTypeParameterInstantiation<'a>, out: &mut String) {
        out.push('<');
        for (k, t) in a.params.iter().enumerate() {
            if k > 0 {
                out.push_str(", ");
            }
            self.emit_type(f, t, Prec::Conditional, out);
        }
        out.push('>');
    }

    fn emit_type_parameters(&mut self, f: FileId, tps: Option<&'a TSTypeParameterDeclaration<'a>>, out: &mut String) {
        let Some(tps) = tps else { return };
        out.push('<');
        for (k, tp) in tps.params.iter().enumerate() {
            if k > 0 {
                out.push_str(", ");
            }
            if tp.r#const {
                out.push_str("const ");
            }
            if tp.r#in {
                out.push_str("in ");
            }
            if tp.out {
                out.push_str("out ");
            }
            let name = self.declared_type_parameter_name(f, &tp.name);
            out.push_str(&name);
            if let Some(c) = &tp.constraint {
                out.push_str(" extends ");
                self.emit_type(f, c, Prec::Conditional, out);
            }
            if let Some(d) = &tp.default {
                out.push_str(" = ");
                self.emit_type(f, d, Prec::Conditional, out);
            }
        }
        out.push('>');
    }

    fn emit_parameters(&mut self, f: FileId, this: Option<&'a TSThisParameter<'a>>, params: &'a FormalParameters<'a>, out: &mut String) {
        out.push('(');
        let mut first = true;
        if let Some(this) = this {
            out.push_str("this");
            if let Some(a) = &this.type_annotation {
                out.push_str(": ");
                self.emit_type(f, &a.type_annotation, Prec::Conditional, out);
            }
            first = false;
        }
        for p in &params.items {
            if !first {
                out.push_str(", ");
            }
            first = false;
            out.push_str(self.source_text(f, p.pattern.span()));
            if p.optional {
                out.push('?');
            }
            out.push_str(": ");
            match &p.type_annotation {
                Some(a) => self.emit_type(f, &a.type_annotation, Prec::Conditional, out),
                None => out.push_str("any"),
            }
        }
        if let Some(r) = &params.rest {
            if !first {
                out.push_str(", ");
            }
            out.push_str("...");
            out.push_str(self.source_text(f, r.rest.argument.span()));
            out.push_str(": ");
            match &r.type_annotation {
                Some(a) => self.emit_type(f, &a.type_annotation, Prec::Conditional, out),
                None => out.push_str("any"),
            }
        }
        out.push(')');
    }

    fn emit_tuple_element(&mut self, f: FileId, e: &'a TSTupleElement<'a>, out: &mut String) {
        match e {
            TSTupleElement::TSOptionalType(o) => {
                self.emit_postfix_operand(f, &o.type_annotation, out);
                out.push('?');
            }
            TSTupleElement::TSRestType(r) => {
                out.push_str("...");
                self.emit_type(f, &r.type_annotation, Prec::Conditional, out);
            }
            other => match other.as_ts_type() {
                Some(t) => self.emit_type(f, t, Prec::Conditional, out),
                None => out.push_str(self.source_text(f, other.span())),
            },
        }
    }

    fn emit_named_tuple_member(&mut self, f: FileId, n: &'a TSNamedTupleMember<'a>, out: &mut String) {
        out.push_str(n.label.name.as_str());
        if n.optional {
            out.push('?');
        }
        out.push_str(": ");
        self.emit_tuple_element(f, &n.element_type, out);
    }

    fn emit_signature_member(&mut self, f: FileId, m: &'a TSSignature<'a>, out: &mut String) {
        match m {
            TSSignature::TSPropertySignature(p) => {
                if p.readonly {
                    out.push_str("readonly ");
                }
                self.emit_property_key(f, &p.key, p.computed, out);
                if p.optional {
                    out.push('?');
                }
                out.push_str(": ");
                match &p.type_annotation {
                    Some(a) => self.emit_type(f, &a.type_annotation, Prec::Conditional, out),
                    None => out.push_str("any"),
                }
                out.push(';');
            }
            TSSignature::TSMethodSignature(ms) => {
                match ms.kind {
                    TSMethodSignatureKind::Get => out.push_str("get "),
                    TSMethodSignatureKind::Set => out.push_str("set "),
                    TSMethodSignatureKind::Method => {}
                }
                self.emit_property_key(f, &ms.key, ms.computed, out);
                if ms.optional {
                    out.push('?');
                }
                let scope = self.enter_signature_scope(f, ms.type_parameters.as_deref(), &ms.params);
                self.emit_type_parameters(f, ms.type_parameters.as_deref(), out);
                self.emit_parameters(f, ms.this_param.as_deref(), &ms.params, out);
                self.emit_member_return(f, ms.return_type.as_deref(), out);
                self.exit_reuse_scope(scope);
                out.push(';');
            }
            TSSignature::TSCallSignatureDeclaration(c) => {
                let scope = self.enter_signature_scope(f, c.type_parameters.as_deref(), &c.params);
                self.emit_type_parameters(f, c.type_parameters.as_deref(), out);
                self.emit_parameters(f, c.this_param.as_deref(), &c.params, out);
                self.emit_member_return(f, c.return_type.as_deref(), out);
                self.exit_reuse_scope(scope);
                out.push(';');
            }
            TSSignature::TSConstructSignatureDeclaration(c) => {
                out.push_str("new ");
                let scope = self.enter_signature_scope(f, c.type_parameters.as_deref(), &c.params);
                self.emit_type_parameters(f, c.type_parameters.as_deref(), out);
                self.emit_parameters(f, None, &c.params, out);
                self.emit_member_return(f, c.return_type.as_deref(), out);
                self.exit_reuse_scope(scope);
                out.push(';');
            }
            TSSignature::TSIndexSignature(i) => {
                if i.readonly {
                    out.push_str("readonly ");
                }
                out.push('[');
                let p = &i.parameter;
                out.push_str(p.name.as_str());
                out.push_str(": ");
                self.emit_type(f, &p.type_annotation.type_annotation, Prec::Conditional, out);
                out.push_str("]: ");
                self.emit_type(f, &i.type_annotation.type_annotation, Prec::Conditional, out);
                out.push(';');
            }
        }
    }

    fn emit_property_key(&mut self, f: FileId, key: &'a PropertyKey<'a>, computed: bool, out: &mut String) {
        let text = self.source_text(f, key.span());
        if computed {
            out.push('[');
            out.push_str(text);
            out.push(']');
        } else {
            out.push_str(text);
        }
    }

    /// A written type name as the node builder keeps it
    /// (`trackExistingEntityName`): a type parameter under the name the
    /// printer gave it, a name whose first identifier reaches the same
    /// accessible symbol from where the type is shown as written, and any
    /// other one rewritten to the accessible chain naming the whole, or the
    /// reuse abandoned where there is none.
    fn reused_type_name(&mut self, f: FileId, name: &'a TSTypeName<'a>) -> String {
        let meaning = if matches!(name, TSTypeName::QualifiedName(_)) { SymbolFlags::NAMESPACE } else { SymbolFlags::TYPE };
        self.reused_entity_name(f, name, meaning, meaning)
    }

    fn reused_entity_name(&mut self, f: FileId, name: &'a TSTypeName<'a>, leftmost_meaning: SymbolFlags, meaning: SymbolFlags) -> String {
        let written = self.source_text(f, name.span()).to_string();
        let mut root = name;
        while let TSTypeName::QualifiedName(q) = root {
            root = &q.left;
        }
        let TSTypeName::IdentifierReference(root) = root else { return written };
        let at_declaration = self.resolve_reference(f, root);
        if let Some(s) = at_declaration
            && self.symbols.get(s).flags.intersects(SymbolFlags::TYPE_PARAMETER)
        {
            let tp = self.get_declared_type_of_symbol(s);
            if let Some(m) = self.generic.print_mapper
                && self.instantiate_type(tp, Some(m)) != tp
            {
                self.generic.reuse_failed = true;
            }
            let renamed = self.type_parameter_name(tp);
            return format!("{renamed}{}", &written[root.name.len()..]);
        }
        let at_site = self.first_symbol_named_at_site(root.name.as_str());
        let mut error = match (at_declaration, at_site) {
            (Some(_), None) => true,
            (Some(d), Some(s)) => self.resolve_alias(d) != self.resolve_alias(s),
            _ => false,
        };
        if !error && let Some(sym) = at_site.or(at_declaration) {
            let symbol = self.symbols.get(sym);
            let parameter = symbol.flags.intersects(SymbolFlags::FUNCTION_SCOPED_VARIABLE)
                && symbol.value_declaration.is_some_and(|d| matches!(self.kind(d), AstKind::FormalParameter(_) | AstKind::FormalParameterRest(_)));
            if !parameter && !self.is_symbol_accessible(sym, leftmost_meaning) {
                error = true;
            }
        }
        if !error {
            return written;
        }
        // `serializeTypeName`: the whole name's symbol, where it is
        // accessible, written as it is reached from where the type is shown.
        match self.resolve_type_name(f, name) {
            Some(full) if self.is_symbol_accessible(full, meaning) => self.qualified_name_for(full, meaning),
            _ => {
                self.generic.reuse_failed = true;
                written
            }
        }
    }

    /// The written annotation of a declaration a parameter, property or
    /// variable symbol has, and whether it is optional.
    pub(crate) fn declaration_annotation(&self, d: Decl) -> Option<(&'a TSType<'a>, bool)> {
        match self.kind(d) {
            AstKind::FormalParameter(p) => p.type_annotation.as_deref().map(|a| (&a.type_annotation, p.optional)),
            AstKind::FormalParameterRest(r) => r.type_annotation.as_deref().map(|a| (&a.type_annotation, false)),
            AstKind::TSPropertySignature(p) => p.type_annotation.as_deref().map(|a| (&a.type_annotation, p.optional)),
            AstKind::PropertyDefinition(p) => p.type_annotation.as_deref().map(|a| (&a.type_annotation, p.optional)),
            AstKind::VariableDeclarator(v) => v.type_annotation.as_deref().map(|a| (&a.type_annotation, false)),
            _ => None,
        }
    }

    /// A signature declaration's written return type.
    pub(crate) fn declaration_return_annotation(&self, d: Decl) -> Option<&'a TSType<'a>> {
        let r = match self.kind(d) {
            AstKind::Function(func) => func.return_type.as_deref(),
            AstKind::ArrowFunctionExpression(a) => a.return_type.as_deref(),
            AstKind::TSMethodSignature(m) => m.return_type.as_deref(),
            AstKind::TSCallSignatureDeclaration(c) => c.return_type.as_deref(),
            AstKind::TSConstructSignatureDeclaration(c) => c.return_type.as_deref(),
            AstKind::TSFunctionType(t) => Some(&*t.return_type),
            AstKind::TSConstructorType(t) => Some(&*t.return_type),
            AstKind::MethodDefinition(m) => m.value.return_type.as_deref(),
            _ => None,
        };
        r.map(|a| &a.type_annotation)
    }
}

/// `GetTypeNodePrecedence`.
fn type_node_precedence(t: &TSType<'_>) -> Prec {
    match t {
        TSType::TSConditionalType(_) => Prec::Conditional,
        TSType::TSFunctionType(_) | TSType::TSConstructorType(_) => Prec::Function,
        TSType::TSUnionType(_) => Prec::Union,
        TSType::TSIntersectionType(_) => Prec::Intersection,
        TSType::TSTypeOperatorType(_) | TSType::TSTypeQuery(_) => Prec::TypeOperator,
        TSType::TSInferType(i) if i.type_parameter.constraint.is_some() => Prec::Function,
        TSType::TSInferType(_) => Prec::TypeOperator,
        TSType::TSIndexedAccessType(_) | TSType::TSArrayType(_) => Prec::Postfix,
        _ => Prec::NonArray,
    }
}
