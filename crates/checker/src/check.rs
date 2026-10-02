//! `checkSourceFile` and `checkSourceElement`: every statement of a file
//! checked once, which checks every expression in it and leaves its type
//! where `getTypeAtLocation` reads it.

use oxc_ast::ast::*;

use crate::checker::Checker;
use crate::symbol::{Decl, FileId};

impl<'a> Checker<'a> {
    pub fn check_source_file(&mut self, f: FileId) {
        if !self.checked_files.insert(f) {
            return;
        }
        let program: &'a Program<'a> = self.files[f as usize].program;
        self.check_statements(f, &program.body);
        self.check_deferred_nodes();
    }

    /// `checkNodeDeferred`: a node checked once, after the statements
    /// around it.
    pub(crate) fn check_node_deferred(&mut self, d: Decl) {
        if self.deferred_seen.insert(d) {
            self.deferred.push(d);
        }
    }

    /// `checkDeferredNodes`, in the order they were deferred, including
    /// those deferred while checking them.
    fn check_deferred_nodes(&mut self) {
        let mut i = 0;
        while i < self.deferred.len() {
            let d = self.deferred[i];
            self.check_function_expression_body(d);
            i += 1;
        }
        self.deferred.clear();
    }

    fn check_statements(&mut self, f: FileId, list: &'a [Statement<'a>]) {
        for s in list {
            self.check_statement(f, s);
        }
    }

    pub(crate) fn check_statement_in_body(&mut self, f: FileId, s: &'a Statement<'a>) {
        self.check_statement(f, s);
    }

    fn check_statement(&mut self, f: FileId, s: &'a Statement<'a>) {
        self.instantiation_count = 0;
        match s {
            Statement::ExpressionStatement(e) => {
                self.check_expression(f, &e.expression);
            }
            Statement::BlockStatement(b) => self.check_statements(f, &b.body),
            Statement::ReturnStatement(r) => {
                if let Some(e) = &r.argument {
                    self.check_expression_cached(f, e);
                }
            }
            Statement::IfStatement(i) => {
                self.check_expression(f, &i.test);
                self.check_statement(f, &i.consequent);
                if let Some(a) = &i.alternate {
                    self.check_statement(f, a);
                }
            }
            Statement::ForStatement(x) => {
                if let Some(init) = &x.init {
                    match init {
                        ForStatementInit::VariableDeclaration(v) => self.check_variable_declaration(f, v),
                        other => {
                            if let Some(e) = other.as_expression() {
                                self.check_expression(f, e);
                            }
                        }
                    }
                }
                if let Some(t) = &x.test {
                    self.check_expression(f, t);
                }
                if let Some(u) = &x.update {
                    self.check_expression(f, u);
                }
                self.check_statement(f, &x.body);
            }
            Statement::ForInStatement(x) => {
                self.check_expression(f, &x.right);
                self.check_for_left(f, &x.left);
                self.check_statement(f, &x.body);
            }
            Statement::ForOfStatement(x) => {
                self.check_expression(f, &x.right);
                self.check_for_left(f, &x.left);
                self.check_statement(f, &x.body);
            }
            Statement::WhileStatement(w) => {
                self.check_expression(f, &w.test);
                self.check_statement(f, &w.body);
            }
            Statement::DoWhileStatement(w) => {
                self.check_statement(f, &w.body);
                self.check_expression(f, &w.test);
            }
            Statement::ThrowStatement(t) => {
                self.check_expression(f, &t.argument);
            }
            Statement::TryStatement(t) => {
                self.check_statements(f, &t.block.body);
                if let Some(h) = &t.handler {
                    self.check_statements(f, &h.body.body);
                }
                if let Some(fin) = &t.finalizer {
                    self.check_statements(f, &fin.body);
                }
            }
            Statement::SwitchStatement(sw) => {
                self.check_expression(f, &sw.discriminant);
                for c in &sw.cases {
                    if let Some(t) = &c.test {
                        self.check_expression(f, t);
                    }
                    self.check_statements(f, &c.consequent);
                }
            }
            Statement::LabeledStatement(l) => self.check_statement(f, &l.body),
            Statement::VariableDeclaration(v) => self.check_variable_declaration(f, v),
            Statement::FunctionDeclaration(func) => self.check_function_body(f, func),
            Statement::ClassDeclaration(c) => self.check_class(f, c),
            Statement::ExportDeclaration(e) => self.check_declaration(f, &e.declaration),
            Statement::ExportDefaultDeclaration(e) => match &e.declaration {
                ExportDefaultDeclarationKind::FunctionDeclaration(func) => self.check_function_body(f, func),
                ExportDefaultDeclarationKind::ClassDeclaration(c) => self.check_class(f, c),
                other => {
                    if let Some(e) = other.as_expression() {
                        self.check_expression_cached(f, e);
                    }
                }
            },
            Statement::TSNamespaceDeclaration(n) => self.check_namespace(f, n),
            Statement::TSEnumDeclaration(e) => self.check_enum_declaration(f, e),
            Statement::TSExportAssignment(e) => {
                self.check_expression_cached(f, &e.expression);
            }
            _ => {}
        }
    }

    fn check_namespace(&mut self, f: FileId, n: &'a TSNamespaceDeclaration<'a>) {
        match &n.body {
            TSNamespaceDeclarationBody::TSModuleBlock(b) => self.check_statements(f, &b.body),
            TSNamespaceDeclarationBody::TSNamespaceDeclaration(inner) => self.check_namespace(f, inner),
        }
    }

    fn check_declaration(&mut self, f: FileId, d: &'a Declaration<'a>) {
        match d {
            Declaration::VariableDeclaration(v) => self.check_variable_declaration(f, v),
            Declaration::FunctionDeclaration(func) => self.check_function_body(f, func),
            Declaration::ClassDeclaration(c) => self.check_class(f, c),
            Declaration::TSNamespaceDeclaration(n) => self.check_namespace(f, n),
            Declaration::TSEnumDeclaration(e) => self.check_enum_declaration(f, e),
            _ => {}
        }
    }

    fn check_for_left(&mut self, f: FileId, left: &'a ForStatementLeft<'a>) {
        if let ForStatementLeft::VariableDeclaration(v) = left {
            for d in &v.declarations {
                self.check_binding_pattern_defaults(f, &d.id);
            }
        }
    }

    pub(crate) fn check_variable_declaration(&mut self, f: FileId, v: &'a VariableDeclaration<'a>) {
        for d in &v.declarations {
            if let Some(a) = &d.type_annotation {
                self.get_type_from_type_node(f, &a.type_annotation);
            }
            if let Some(init) = &d.init {
                self.check_expression_cached(f, init);
            }
            self.check_binding_pattern_defaults(f, &d.id);
        }
    }

    fn check_binding_pattern_defaults(&mut self, f: FileId, p: &'a BindingPattern<'a>) {
        match p {
            BindingPattern::AssignmentPattern(a) => {
                self.check_expression_cached(f, &a.right);
                self.check_binding_pattern_defaults(f, &a.left);
            }
            BindingPattern::ObjectPattern(o) => {
                for prop in &o.properties {
                    if prop.computed
                        && let Some(k) = prop.key.as_expression()
                    {
                        self.check_expression_cached(f, k);
                    }
                    self.check_binding_pattern_defaults(f, &prop.value);
                }
                if let Some(r) = &o.rest {
                    self.check_binding_pattern_defaults(f, &r.argument);
                }
            }
            BindingPattern::ArrayPattern(a) => {
                for el in a.elements.iter().flatten() {
                    self.check_binding_pattern_defaults(f, el);
                }
                if let Some(r) = &a.rest {
                    self.check_binding_pattern_defaults(f, &r.argument);
                }
            }
            BindingPattern::BindingIdentifier(_) => {}
        }
    }

    pub(crate) fn check_parameters(&mut self, f: FileId, params: &'a FormalParameters<'a>) {
        for p in &params.items {
            if let Some(i) = &p.initializer {
                self.check_expression_cached(f, i);
            }
            self.check_binding_pattern_defaults(f, &p.pattern);
        }
    }

    /// `checkTypeParameters`: each type parameter's type is made before
    /// anything its signature names, which is the order types are created
    /// in and so the order a union lists them in.
    pub(crate) fn check_type_parameters(&mut self, f: FileId, tps: Option<&'a TSTypeParameterDeclaration<'a>>) {
        let Some(tps) = tps else { return };
        for tp in &tps.params {
            if let Some(s) = self.binding_symbol(f, &tp.name) {
                self.get_declared_type_of_symbol(s);
            }
            if let Some(c) = &tp.constraint {
                self.get_type_from_type_node(f, c);
            }
            if let Some(d) = &tp.default {
                self.get_type_from_type_node(f, d);
            }
        }
    }

    /// `checkSignatureDeclaration` as far as the types it makes: the type
    /// parameters, then each parameter's annotation, then the return type's.
    fn check_signature_types(&mut self, f: FileId, func: &'a Function<'a>) {
        self.check_type_parameters(f, func.type_parameters.as_deref());
        for p in &func.params.items {
            if let Some(a) = &p.type_annotation {
                self.get_type_from_type_node(f, &a.type_annotation);
            }
        }
        if let Some(r) = &func.params.rest
            && let Some(a) = &r.type_annotation
        {
            self.get_type_from_type_node(f, &a.type_annotation);
        }
        if let Some(r) = &func.return_type {
            self.get_type_from_type_node(f, &r.type_annotation);
        }
    }

    pub(crate) fn check_function_body(&mut self, f: FileId, func: &'a Function<'a>) {
        self.check_signature_types(f, func);
        self.check_parameters(f, &func.params);
        if let Some(b) = &func.body {
            self.check_statements(f, &b.statements);
        }
    }

    pub(crate) fn check_class(&mut self, f: FileId, c: &'a Class<'a>) {
        if let Some(h) = &c.heritage {
            self.check_expression(f, &h.expression);
        }
        for el in &c.body.body {
            match el {
                ClassElement::MethodDefinition(m) => {
                    if m.computed
                        && let Some(k) = m.key.as_expression()
                    {
                        self.check_expression_cached(f, k);
                    }
                    self.check_function_body(f, &m.value);
                }
                ClassElement::PropertyDefinition(p) => {
                    if p.computed
                        && let Some(k) = p.key.as_expression()
                    {
                        self.check_expression_cached(f, k);
                    }
                    if let Some(v) = &p.value {
                        self.check_expression_cached(f, v);
                    }
                }
                ClassElement::AccessorProperty(p) => {
                    if let Some(v) = &p.value {
                        self.check_expression_cached(f, v);
                    }
                }
                ClassElement::StaticBlock(b) => self.check_statements(f, &b.body),
                ClassElement::TSIndexSignature(_) => {}
            }
        }
    }

    /// `checkEnumDeclaration`: the members' values, and each initializer
    /// checked.
    fn check_enum_declaration(&mut self, f: FileId, e: &'a TSEnumDeclaration<'a>) {
        for m in &e.body.members {
            self.enum_member_value(Self::decl(f, m.node_id()));
            if let Some(init) = &m.initializer {
                self.check_expression(f, init);
            }
        }
    }
}
