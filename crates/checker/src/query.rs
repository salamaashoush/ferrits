//! `getTypeAtLocation`: the type at a node of the syntax, which is what a
//! test compares against `tsc`'s own baselines.

use oxc_ast::AstKind;
use oxc_ast::ast::*;
use oxc_syntax::node::NodeId;
use rustc_hash::FxHashMap;

use crate::checker::Checker;
use crate::symbol::FileId;
use crate::types::TypeId;

impl<'a> Checker<'a> {
    pub fn type_at_node(&mut self, f: FileId, node: NodeId) -> Option<TypeId> {
        let kind = self.kind(crate::symbol::Decl { file: f, node });
        match kind {
            AstKind::BindingIdentifier(id) => {
                let s = self.binding_symbol(f, id)?;
                Some(self.get_type_of_symbol(s))
            }
            AstKind::IdentifierReference(id) => {
                let s = self.resolve_reference(f, id)?;
                let s = self.resolve_alias(s);
                Some(self.get_type_of_symbol(s))
            }
            _ => {
                let e = *self.expression_index(f).get(&node)?;
                Some(self.check_expression_cached(f, e))
            }
        }
    }

    fn expression_index(&mut self, f: FileId) -> &FxHashMap<NodeId, &'a Expression<'a>> {
        if !self.expressions.contains_key(&f) {
            let program: &'a Program<'a> = self.files[f as usize].program;
            let mut out = FxHashMap::default();
            index_expressions(program, &mut out);
            self.expressions.insert(f, out);
        }
        &self.expressions[&f]
    }
}

/// Every expression of a program by node, found by walking the `&'a`
/// syntax by hand so each reference keeps the program's lifetime.
fn index_expressions<'a>(program: &'a Program<'a>, out: &mut FxHashMap<NodeId, &'a Expression<'a>>) {
    for s in &program.body {
        stmt(s, out);
    }
}

fn stmts<'a>(list: &'a [Statement<'a>], out: &mut FxHashMap<NodeId, &'a Expression<'a>>) {
    for s in list {
        stmt(s, out);
    }
}

fn stmt<'a>(s: &'a Statement<'a>, out: &mut FxHashMap<NodeId, &'a Expression<'a>>) {
    match s {
        Statement::ExpressionStatement(e) => expr(&e.expression, out),
        Statement::BlockStatement(b) => stmts(&b.body, out),
        Statement::ReturnStatement(r) => {
            if let Some(e) = &r.argument {
                expr(e, out);
            }
        }
        Statement::IfStatement(i) => {
            expr(&i.test, out);
            stmt(&i.consequent, out);
            if let Some(a) = &i.alternate {
                stmt(a, out);
            }
        }
        Statement::ForStatement(f) => {
            if let Some(init) = &f.init {
                match init {
                    ForStatementInit::VariableDeclaration(v) => var(v, out),
                    other => {
                        if let Some(e) = other.as_expression() {
                            expr(e, out);
                        }
                    }
                }
            }
            if let Some(t) = &f.test {
                expr(t, out);
            }
            if let Some(u) = &f.update {
                expr(u, out);
            }
            stmt(&f.body, out);
        }
        Statement::ForInStatement(f) => {
            expr(&f.right, out);
            if let ForStatementLeft::VariableDeclaration(v) = &f.left {
                var(v, out);
            }
            stmt(&f.body, out);
        }
        Statement::ForOfStatement(f) => {
            expr(&f.right, out);
            if let ForStatementLeft::VariableDeclaration(v) = &f.left {
                var(v, out);
            }
            stmt(&f.body, out);
        }
        Statement::WhileStatement(w) => {
            expr(&w.test, out);
            stmt(&w.body, out);
        }
        Statement::DoWhileStatement(w) => {
            stmt(&w.body, out);
            expr(&w.test, out);
        }
        Statement::ThrowStatement(t) => expr(&t.argument, out),
        Statement::TryStatement(t) => {
            stmts(&t.block.body, out);
            if let Some(h) = &t.handler {
                stmts(&h.body.body, out);
            }
            if let Some(fin) = &t.finalizer {
                stmts(&fin.body, out);
            }
        }
        Statement::SwitchStatement(sw) => {
            expr(&sw.discriminant, out);
            for c in &sw.cases {
                if let Some(t) = &c.test {
                    expr(t, out);
                }
                stmts(&c.consequent, out);
            }
        }
        Statement::LabeledStatement(l) => stmt(&l.body, out),
        Statement::VariableDeclaration(v) => var(v, out),
        Statement::FunctionDeclaration(f) => function(f, out),
        Statement::ClassDeclaration(c) => class(c, out),
        Statement::ExportDeclaration(e) => declaration(&e.declaration, out),
        Statement::ExportDefaultDeclaration(e) => match &e.declaration {
            ExportDefaultDeclarationKind::FunctionDeclaration(f) => function(f, out),
            ExportDefaultDeclarationKind::ClassDeclaration(c) => class(c, out),
            other => {
                if let Some(e) = other.as_expression() {
                    expr(e, out);
                }
            }
        },
        Statement::TSNamespaceDeclaration(n) => {
            if let TSNamespaceDeclarationBody::TSModuleBlock(b) = &n.body {
                stmts(&b.body, out);
            }
        }
        _ => {}
    }
}

fn declaration<'a>(d: &'a Declaration<'a>, out: &mut FxHashMap<NodeId, &'a Expression<'a>>) {
    match d {
        Declaration::VariableDeclaration(v) => var(v, out),
        Declaration::FunctionDeclaration(f) => function(f, out),
        Declaration::ClassDeclaration(c) => class(c, out),
        _ => {}
    }
}

fn var<'a>(v: &'a VariableDeclaration<'a>, out: &mut FxHashMap<NodeId, &'a Expression<'a>>) {
    for d in &v.declarations {
        if let Some(e) = &d.init {
            expr(e, out);
        }
    }
}

fn function<'a>(f: &'a Function<'a>, out: &mut FxHashMap<NodeId, &'a Expression<'a>>) {
    for p in &f.params.items {
        if let Some(i) = &p.initializer {
            expr(i, out);
        }
    }
    if let Some(b) = &f.body {
        stmts(&b.statements, out);
    }
}

fn class<'a>(c: &'a Class<'a>, out: &mut FxHashMap<NodeId, &'a Expression<'a>>) {
    if let Some(h) = &c.heritage {
        expr(&h.expression, out);
    }
    for el in &c.body.body {
        match el {
            ClassElement::MethodDefinition(m) => function(&m.value, out),
            ClassElement::PropertyDefinition(p) => {
                if let Some(v) = &p.value {
                    expr(v, out);
                }
            }
            ClassElement::StaticBlock(b) => stmts(&b.body, out),
            _ => {}
        }
    }
}

fn args<'a>(list: &'a [Argument<'a>], out: &mut FxHashMap<NodeId, &'a Expression<'a>>) {
    for a in list {
        match a {
            Argument::SpreadElement(s) => expr(&s.argument, out),
            other => {
                if let Some(e) = other.as_expression() {
                    expr(e, out);
                }
            }
        }
    }
}

fn expr<'a>(e: &'a Expression<'a>, out: &mut FxHashMap<NodeId, &'a Expression<'a>>) {
    out.insert(e.node_id(), e);
    match e {
        Expression::ParenthesizedExpression(p) => expr(&p.expression, out),
        Expression::TSAsExpression(a) => expr(&a.expression, out),
        Expression::TSSatisfiesExpression(a) => expr(&a.expression, out),
        Expression::TSNonNullExpression(a) => expr(&a.expression, out),
        Expression::TSTypeAssertion(a) => expr(&a.expression, out),
        Expression::AwaitExpression(a) => expr(&a.argument, out),
        Expression::UnaryExpression(u) => expr(&u.argument, out),
        Expression::BinaryExpression(b) => {
            expr(&b.left, out);
            expr(&b.right, out);
        }
        Expression::LogicalExpression(b) => {
            expr(&b.left, out);
            expr(&b.right, out);
        }
        Expression::ConditionalExpression(c) => {
            expr(&c.test, out);
            expr(&c.consequent, out);
            expr(&c.alternate, out);
        }
        Expression::AssignmentExpression(a) => {
            if let Some(t) = a.left.as_simple_assignment_target()
                && let Some(m) = t.as_member_expression()
            {
                expr(m.object(), out);
            }
            expr(&a.right, out);
        }
        Expression::SequenceExpression(s) => {
            for x in &s.expressions {
                expr(x, out);
            }
        }
        Expression::ArrayExpression(a) => {
            for el in &a.elements {
                match el {
                    ArrayExpressionElement::SpreadElement(s) => expr(&s.argument, out),
                    other => {
                        if let Some(x) = other.as_expression() {
                            expr(x, out);
                        }
                    }
                }
            }
        }
        Expression::ObjectExpression(o) => {
            for p in &o.properties {
                match p {
                    ObjectPropertyKind::ObjectProperty(p) => expr(&p.value, out),
                    ObjectPropertyKind::SpreadProperty(s) => expr(&s.argument, out),
                }
            }
        }
        Expression::CallExpression(c) => {
            expr(&c.callee, out);
            args(&c.arguments, out);
        }
        Expression::NewExpression(c) => {
            expr(&c.callee, out);
            args(&c.arguments, out);
        }
        Expression::StaticMemberExpression(m) => expr(&m.object, out),
        Expression::ComputedMemberExpression(m) => {
            expr(&m.object, out);
            expr(&m.expression, out);
        }
        Expression::PrivateFieldExpression(m) => expr(&m.object, out),
        Expression::TemplateLiteral(t) => {
            for x in &t.expressions {
                expr(x, out);
            }
        }
        Expression::TaggedTemplateExpression(t) => {
            expr(&t.tag, out);
            for x in &t.quasi.expressions {
                expr(x, out);
            }
        }
        Expression::ArrowFunctionExpression(a) => match &a.body {
            ArrowFunctionBody::FunctionBody(b) => stmts(&b.statements, out),
            other => {
                if let Some(x) = other.as_expression() {
                    expr(x, out);
                }
            }
        },
        Expression::FunctionExpression(f) => function(f, out),
        Expression::ClassExpression(c) => class(c, out),
        Expression::YieldExpression(y) => {
            if let Some(a) = &y.argument {
                expr(a, out);
            }
        }
        Expression::ChainExpression(c) => match &c.expression {
            ChainElement::CallExpression(call) => {
                expr(&call.callee, out);
                args(&call.arguments, out);
            }
            ChainElement::StaticMemberExpression(m) => expr(&m.object, out),
            ChainElement::ComputedMemberExpression(m) => {
                expr(&m.object, out);
                expr(&m.expression, out);
            }
            ChainElement::PrivateFieldExpression(m) => expr(&m.object, out),
            ChainElement::TSNonNullExpression(n) => expr(&n.expression, out),
        },
        _ => {}
    }
}
