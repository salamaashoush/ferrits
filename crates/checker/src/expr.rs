//! `checkExpression`: the type of an expression where it is written. This
//! holds the forms a declaration's initialiser most often is; calls,
//! contextual typing and inference are ported after the relations they
//! stand on.

use oxc_ast::ast::*;

use crate::checker::{Checker, UnionReduction};
use crate::symbol::FileId;
use crate::types::*;

impl<'a> Checker<'a> {
    pub fn check_expression_cached(&mut self, f: FileId, e: &'a Expression<'a>) -> TypeId {
        let key = Self::decl(f, e.node_id());
        if let Some(t) = self.node_types.get(&key) {
            return *t;
        }
        let t = self.check_expression(f, e);
        self.node_types.insert(key, t);
        t
    }

    pub fn check_expression(&mut self, f: FileId, e: &'a Expression<'a>) -> TypeId {
        match e {
            Expression::StringLiteral(s) => {
                let t = self.get_literal_type(Literal::Str(s.value.to_string()));
                self.get_fresh_literal(t)
            }
            Expression::NumericLiteral(n) => {
                let t = self.get_literal_type(Literal::num(n.value));
                self.get_fresh_literal(t)
            }
            Expression::BigIntLiteral(b) => {
                let t = self.get_literal_type(Literal::BigInt(b.value.to_string()));
                self.get_fresh_literal(t)
            }
            Expression::BooleanLiteral(b) => if b.value { self.true_fresh } else { self.false_fresh },
            Expression::NullLiteral(_) => self.null,
            Expression::TemplateLiteral(t) if t.expressions.is_empty() => {
                let text: String = t.quasis.iter().map(|q| q.value.cooked.as_ref().map_or_else(|| q.value.raw.to_string(), ToString::to_string)).collect();
                let lit = self.get_literal_type(Literal::Str(text));
                self.get_fresh_literal(lit)
            }
            Expression::TemplateLiteral(t) => {
                for x in &t.expressions {
                    self.check_expression_cached(f, x);
                }
                self.string
            }
            Expression::RegExpLiteral(_) => self.global_type("RegExp").unwrap_or(self.error),
            Expression::ParenthesizedExpression(p) => self.check_expression_cached(f, &p.expression),
            Expression::Identifier(id) if id.name == "undefined" && self.resolve_reference(f, id).is_none_or(|s| self.symbols.globals.get("undefined") == Some(&s)) => {
                self.undefined
            }
            Expression::Identifier(id) => match self.resolve_reference(f, id) {
                Some(s) => {
                    let s = self.resolve_alias(s);
                    self.get_type_of_symbol(s)
                }
                None => self.error,
            },
            Expression::UnaryExpression(u) => {
                use oxc_syntax::operator::UnaryOperator as U;
                match (u.operator, &u.argument) {
                    (U::UnaryNegation, Expression::NumericLiteral(n)) => {
                        let t = self.get_literal_type(Literal::num(-n.value));
                        self.get_fresh_literal(t)
                    }
                    (U::Typeof, _) => self.string,
                    (U::LogicalNot, _) => self.boolean,
                    (U::Void, _) => self.undefined,
                    _ => self.number,
                }
            }
            Expression::ArrayExpression(a) => {
                let mut elems = Vec::new();
                for el in &a.elements {
                    match el {
                        ArrayExpressionElement::SpreadElement(s) => {
                            let t = self.check_expression_cached(f, &s.argument);
                            elems.push(self.array_element_type(t).unwrap_or(self.any));
                        }
                        ArrayExpressionElement::Elision(_) => elems.push(self.undefined),
                        other => {
                            if let Some(x) = other.as_expression() {
                                let t = self.check_expression_cached(f, x);
                                elems.push(t);
                            }
                        }
                    }
                }
                let element = if elems.is_empty() {
                    self.never
                } else {
                    let widened: Vec<TypeId> = elems.iter().map(|t| self.get_widened_literal_type(*t)).collect();
                    self.get_union_type_ex(&widened, UnionReduction::Subtype, None, None)
                };
                self.create_array_type(element, false)
            }
            Expression::ObjectExpression(o) => {
                let sym = self.symbols.declared.get(&Self::decl(f, o.node_id())).copied();
                let t = self.create_anonymous_type(sym, None);
                self.types[t.0 as usize].object_flags |= ObjectFlags::OBJECT_LITERAL | ObjectFlags::FRESH_LITERAL;
                t
            }
            Expression::TSAsExpression(a) => {
                let is_const = matches!(&a.type_annotation, TSType::TSTypeReference(r) if matches!(&r.type_name, TSTypeName::IdentifierReference(i) if i.name == "const"));
                let inner = self.check_expression_cached(f, &a.expression);
                if is_const { self.get_regular_type(inner) } else { self.get_type_from_type_node(f, &a.type_annotation) }
            }
            Expression::TSSatisfiesExpression(s) => self.check_expression_cached(f, &s.expression),
            Expression::TSNonNullExpression(n) => {
                let t = self.check_expression_cached(f, &n.expression);
                self.remove_nullable(t)
            }
            Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_) => {
                let d = Self::decl(f, e.node_id());
                match self.signature_of_function_expression(d) {
                    Some(sig) => self.anonymous_with_signatures(vec![sig], Vec::new()),
                    None => self.error,
                }
            }
            _ => self.any,
        }
    }

    fn signature_of_function_expression(&mut self, d: crate::symbol::Decl) -> Option<SignatureId> {
        match self.kind(d) {
            oxc_ast::AstKind::ArrowFunctionExpression(_) => self.signature_of_declaration(d),
            oxc_ast::AstKind::Function(_) => self.signature_of_declaration(d),
            _ => None,
        }
    }

    pub fn remove_nullable(&mut self, t: TypeId) -> TypeId {
        if !self.flags(t).intersects(TypeFlags::UNION) {
            return if self.flags(t).intersects(TypeFlags::NULLABLE) { self.never } else { t };
        }
        let kept: Vec<TypeId> = self.ty(t).types().iter().copied().filter(|m| !self.flags(*m).intersects(TypeFlags::NULLABLE)).collect();
        self.get_union_type(&kept)
    }

    /// A signature with no annotated return: `void` where the body returns
    /// nothing, `any` until return statements are checked.
    pub(crate) fn inferred_return_type(&mut self, s: SignatureId) -> TypeId {
        let Some(d) = self.signature(s).declaration else { return self.any };
        let body = match self.kind(d) {
            oxc_ast::AstKind::Function(func) => func.body.as_deref(),
            oxc_ast::AstKind::MethodDefinition(m) => m.value.body.as_deref(),
            oxc_ast::AstKind::ArrowFunctionExpression(a) => match &a.body {
                ArrowFunctionBody::FunctionBody(b) => Some(&**b),
                other => {
                    let Some(e) = other.as_expression() else { return self.any };
                    let t = self.check_expression_cached(d.file, e);
                    return self.get_widened_literal_type(t);
                }
            },
            _ => None,
        };
        let Some(body) = body else { return self.any };
        let mut returns = Vec::new();
        collect_returns(&body.statements, &mut returns);
        if returns.is_empty() {
            return self.void;
        }
        let mut types = Vec::new();
        for r in returns {
            match r {
                Some(e) => types.push(self.check_expression_cached(d.file, e)),
                None => types.push(self.undefined),
            }
        }
        let t = self.get_union_type_ex(&types, UnionReduction::Subtype, None, None);
        self.get_widened_literal_type(t)
    }
}

fn collect_returns<'a>(stmts: &'a [Statement<'a>], out: &mut Vec<Option<&'a Expression<'a>>>) {
    for s in stmts {
        collect_returns_stmt(s, out);
    }
}

fn collect_returns_stmt<'a>(s: &'a Statement<'a>, out: &mut Vec<Option<&'a Expression<'a>>>) {
    match s {
        Statement::ReturnStatement(r) => out.push(r.argument.as_ref()),
        Statement::BlockStatement(b) => collect_returns(&b.body, out),
        Statement::IfStatement(i) => {
            collect_returns_stmt(&i.consequent, out);
            if let Some(a) = &i.alternate {
                collect_returns_stmt(a, out);
            }
        }
        Statement::ForStatement(x) => collect_returns_stmt(&x.body, out),
        Statement::ForInStatement(x) => collect_returns_stmt(&x.body, out),
        Statement::ForOfStatement(x) => collect_returns_stmt(&x.body, out),
        Statement::WhileStatement(x) => collect_returns_stmt(&x.body, out),
        Statement::DoWhileStatement(x) => collect_returns_stmt(&x.body, out),
        Statement::LabeledStatement(x) => collect_returns_stmt(&x.body, out),
        Statement::TryStatement(t) => {
            collect_returns(&t.block.body, out);
            if let Some(h) = &t.handler {
                collect_returns(&h.body.body, out);
            }
            if let Some(fin) = &t.finalizer {
                collect_returns(&fin.body, out);
            }
        }
        Statement::SwitchStatement(sw) => {
            for c in &sw.cases {
                collect_returns(&c.consequent, out);
            }
        }
        _ => {}
    }
}
