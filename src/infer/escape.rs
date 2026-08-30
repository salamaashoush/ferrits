//! Pass D: escape analysis. Which locals outlive the frame that made them,
//! which is what decides where a value can be stack-allocated.

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};
use super::*;

impl<'a> Infer<'a> {
    /// A `const p = new C(...)` whose every use is a field access cannot outlive
    /// its frame, so it becomes an `alloca` and SROA usually deletes it
    /// outright. Nominal class types are what make this cheap: the set of
    /// operations that can be applied to a `C` is closed and known, so
    /// "every use is a field access" is decidable by inspection.
    pub fn escape_pass(&mut self, program: &'a Program<'a>) {
        let mut bodies: Vec<&[Statement<'a>]> = Vec::new();
        let mut top: Vec<&Statement<'a>> = Vec::new();
        for stmt in crate::loader::top_level(&program.body) {
            match stmt {
                crate::loader::Top::Fn(f) => {
                    if let Some(b) = &f.body {
                        bodies.push(&b.statements);
                    }
                }
                crate::loader::Top::Class(c, _) => {
                    for el in &c.body.body {
                        if let ClassElement::MethodDefinition(m) = el {
                            if let Some(b) = &m.value.body {
                                bodies.push(&b.statements);
                            }
                        }
                    }
                }
                crate::loader::Top::Stmt(other) => top.push(other),
            }
        }
        for b in bodies {
            self.escape_body(b);
        }
        let owned: Vec<&Statement<'a>> = top;
        self.escape_slice(&owned);
    }

    fn escape_body(&mut self, stmts: &'a [Statement<'a>]) {
        let refs: Vec<&Statement<'a>> = stmts.iter().collect();
        self.escape_slice(&refs);
    }

    fn escape_slice(&mut self, stmts: &[&Statement<'a>]) {
        let mut cands: HashMap<SymbolId, NodeId> = HashMap::default();
        for s in stmts {
            self.collect_candidates(s, &mut cands);
        }
        if cands.is_empty() {
            return;
        }
        let mut escaped: HashSet<SymbolId> = HashSet::default();
        for s in stmts {
            self.scan_escapes(s, &cands, &mut escaped);
        }
        for (sym, node) in cands {
            if !escaped.contains(&sym) {
                self.a.stack_new.insert(node);
            }
        }
    }

    fn collect_candidates(&self, s: &'a Statement<'a>, out: &mut HashMap<SymbolId, NodeId>) {
        match s {
            Statement::VariableDeclaration(d) => {
                if d.kind != VariableDeclarationKind::Const {
                    return;
                }
                for x in &d.declarations {
                    let BindingPattern::BindingIdentifier(id) = &x.id else { continue };
                    let Some(Expression::NewExpression(n)) = &x.init else { continue };
                    let Expression::Identifier(c) = &n.callee else { continue };
                    if !self.a.classes.contains_key(c.name.as_str()) {
                        continue;
                    }
                    if let Some(sym) = self.binding_sym(id) {
                        out.insert(sym, x.init.as_ref().unwrap().node_id());
                    }
                }
            }
            Statement::BlockStatement(b) => {
                for x in &b.body {
                    self.collect_candidates(x, out);
                }
            }
            Statement::IfStatement(i) => {
                self.collect_candidates(&i.consequent, out);
                if let Some(a) = &i.alternate {
                    self.collect_candidates(a, out);
                }
            }
            Statement::WhileStatement(w) => self.collect_candidates(&w.body, out),
            Statement::ForStatement(f) => self.collect_candidates(&f.body, out),
            Statement::ForOfStatement(f) => self.collect_candidates(&f.body, out),
            Statement::ForInStatement(f) => self.collect_candidates(&f.body, out),
            _ => {}
        }
    }

    fn scan_escapes(
        &self,
        s: &'a Statement<'a>,
        cands: &HashMap<SymbolId, NodeId>,
        out: &mut HashSet<SymbolId>,
    ) {
        match s {
            Statement::VariableDeclaration(d) => {
                for x in &d.declarations {
                    let is_cand_init = matches!(&x.id, BindingPattern::BindingIdentifier(id)
                        if self.binding_sym(id).is_some_and(|s| cands.contains_key(&s)));
                    if let Some(i) = &x.init {
                        if !is_cand_init {
                            self.esc_expr(i, cands, out);
                        } else if let Expression::NewExpression(n) = i {
                            for a in &n.arguments {
                                if let Some(e) = a.as_expression() {
                                    self.esc_expr(e, cands, out);
                                }
                            }
                        }
                    }
                }
            }
            Statement::ExpressionStatement(e) => self.esc_expr(&e.expression, cands, out),
            Statement::ReturnStatement(r) => {
                if let Some(e) = &r.argument {
                    self.esc_expr(e, cands, out);
                }
            }
            Statement::BlockStatement(b) => {
                for x in &b.body {
                    self.scan_escapes(x, cands, out);
                }
            }
            Statement::IfStatement(i) => {
                self.esc_expr(&i.test, cands, out);
                self.scan_escapes(&i.consequent, cands, out);
                if let Some(a) = &i.alternate {
                    self.scan_escapes(a, cands, out);
                }
            }
            Statement::WhileStatement(w) => {
                self.esc_expr(&w.test, cands, out);
                self.scan_escapes(&w.body, cands, out);
            }
            Statement::ForStatement(f) => {
                if let Some(ForStatementInit::VariableDeclaration(d)) = &f.init {
                    for x in &d.declarations {
                        if let Some(i) = &x.init {
                            self.esc_expr(i, cands, out);
                        }
                    }
                }
                if let Some(t) = &f.test {
                    self.esc_expr(t, cands, out);
                }
                if let Some(u) = &f.update {
                    self.esc_expr(u, cands, out);
                }
                self.scan_escapes(&f.body, cands, out);
            }
            Statement::ForOfStatement(f) => {
                self.esc_expr(&f.right, cands, out);
                self.scan_escapes(&f.body, cands, out);
            }
            Statement::ForInStatement(f) => {
                self.esc_expr(&f.right, cands, out);
                self.scan_escapes(&f.body, cands, out);
            }
            _ => {}
        }
    }

    fn esc_expr(
        &self,
        e: &'a Expression<'a>,
        cands: &HashMap<SymbolId, NodeId>,
        out: &mut HashSet<SymbolId>,
    ) {
        match e {
            // `p.x` consumes `p` safely: the value that flows on is the field,
            // not the object.
            Expression::StaticMemberExpression(m) => {
                if let Expression::Identifier(id) = &m.object {
                    if self.sym_of(id).is_some_and(|s| cands.contains_key(&s)) {
                        return;
                    }
                }
                self.esc_expr(&m.object, cands, out);
            }
            Expression::Identifier(id) => {
                if let Some(s) = self.sym_of(id) {
                    if cands.contains_key(&s) {
                        out.insert(s);
                    }
                }
            }
            Expression::AssignmentExpression(a) => {
                match &a.left {
                    AssignmentTarget::StaticMemberExpression(m) => {
                        if let Expression::Identifier(id) = &m.object {
                            if self.sym_of(id).is_some_and(|s| cands.contains_key(&s)) {
                                self.esc_expr(&a.right, cands, out);
                                return;
                            }
                        }
                        self.esc_expr(&m.object, cands, out);
                    }
                    AssignmentTarget::ComputedMemberExpression(m) => {
                        self.esc_expr(&m.object, cands, out);
                        self.esc_expr(&m.expression, cands, out);
                    }
                    _ => {}
                }
                self.esc_expr(&a.right, cands, out);
            }
            Expression::CallExpression(c) => {
                // A method call receives `this`; treat the receiver as escaping
                // unless the callee is known not to keep it.
                if let Expression::StaticMemberExpression(m) = &c.callee {
                    self.esc_expr(&m.object, cands, out);
                }
                for a in &c.arguments {
                    if let Some(x) = a.as_expression() {
                        self.esc_expr(x, cands, out);
                    }
                }
            }
            Expression::BinaryExpression(b) => {
                self.esc_expr(&b.left, cands, out);
                self.esc_expr(&b.right, cands, out);
            }
            Expression::LogicalExpression(b) => {
                self.esc_expr(&b.left, cands, out);
                self.esc_expr(&b.right, cands, out);
            }
            Expression::ConditionalExpression(c) => {
                self.esc_expr(&c.test, cands, out);
                self.esc_expr(&c.consequent, cands, out);
                self.esc_expr(&c.alternate, cands, out);
            }
            Expression::UnaryExpression(u) => self.esc_expr(&u.argument, cands, out),
            Expression::UpdateExpression(_) => {}
            Expression::ParenthesizedExpression(p) => self.esc_expr(&p.expression, cands, out),
            Expression::TSAsExpression(p) => self.esc_expr(&p.expression, cands, out),
            Expression::TSSatisfiesExpression(p) => self.esc_expr(&p.expression, cands, out),
            Expression::TSNonNullExpression(p) => self.esc_expr(&p.expression, cands, out),
            Expression::ComputedMemberExpression(m) => {
                self.esc_expr(&m.object, cands, out);
                self.esc_expr(&m.expression, cands, out);
            }
            Expression::TemplateLiteral(t) => {
                for x in &t.expressions {
                    self.esc_expr(x, cands, out);
                }
            }
            Expression::NewExpression(n) => {
                for a in &n.arguments {
                    if let Some(x) = a.as_expression() {
                        self.esc_expr(x, cands, out);
                    }
                }
            }
            Expression::ArrayExpression(a) => {
                for x in &a.elements {
                    if let Some(x) = x.as_expression() {
                        self.esc_expr(x, cands, out);
                    }
                }
            }
            _ => {}
        }
    }
}
