//! postgres checked while the program compiles, by postgres's own parser.
//!
//! `src/infer/sql.rs` is the same idea one database over, and the difference
//! between them is the whole design here. sqlite is linked into the compiler,
//! so a statement is *prepared* and sqlite answers everything: the syntax, the
//! names, the types and the errors. Postgres has no embeddable form, so what
//! is linked is its parser and nothing else, and `pg_query_parse` resolves no
//! name at all: `SELECT id FROM nosuch` parses clean.
//!
//! So this file is the syntax half, and it is worth having on its own.
//! Postgres's own message and its own one-based cursor come back for anything
//! it will not take, at compile time rather than on the round trip that
//! discovers it in production:
//!
//!     SELEC id FROM t        syntax error at or near "SELEC"      1
//!     SELECT id, FROM t      syntax error at or near "FROM"      12
//!
//! **A name is never an error here, and that is not conservatism about the
//! binder that is coming.** A postgres database is a server the program did
//! not make. Its tables may be older than the source, so `no such table` about
//! one of them would be a compile error about a program that runs, which is
//! the one failure this feature could have that is worse than not having it.
//! sqlite could say it because `new DatabaseSync(":memory:")` is a database
//! the program provably creates; nothing here is.

use oxc_ast_visit::{walk, Visit};

use super::*;

/// A statement a program wrote out on a postgres connection.
struct PgCall {
    file: FileId,
    text: String,
    /// The argument it was written in, for the position postgres points at.
    at: Span,
}

/// Every `SQL` a file opens, every connection one of them handed out, and
/// every statement written on either.
#[derive(Default)]
struct PgFound {
    conns: HashSet<SymbolId>,
    calls: Vec<PgCall>,
}

/// The names this file can write a postgres pool under.
///
/// Read from the imports rather than taken on trust from the word `SQL`, which
/// `src/infer/sql.rs` does take on trust for `DatabaseSync`. The difference is
/// that `SQL` is a name a program might well have of its own, and reporting
/// postgres's opinion of somebody else's `exec("...")` would be a compile
/// error about a program that runs.
///
/// A re-export through a file of the program's own is not found, and that is
/// the safe direction: what is not found is not checked, which is what every
/// statement got before this file existed.
fn sql_names(p: &Program<'_>) -> (Vec<String>, Vec<String>) {
    let mut direct = Vec::new();
    let mut namespaces = Vec::new();
    for st in &p.body {
        let Statement::ImportDeclaration(d) = st else { continue };
        if d.source.value != "tsllvm:sql" {
            continue;
        }
        let Some(specifiers) = &d.specifiers else { continue };
        for sp in specifiers {
            match sp {
                ImportDeclarationSpecifier::ImportSpecifier(s) if s.imported.name() == "SQL" => {
                    direct.push(s.local.name.as_str().to_string());
                }
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(s) => {
                    namespaces.push(s.local.name.as_str().to_string());
                }
                _ => {}
            }
        }
    }
    (direct, namespaces)
}

impl<'a> Infer<'a> {
    /// Parse every statement the program writes on a postgres connection.
    ///
    /// Syntactic and before the typecheck, which is where it can be: a syntax
    /// error is a fact about the text and needs no type. A tagged template is
    /// the one shape that cannot be checked here, its text depending on what
    /// its substitutions turn out to be, and `tc_sql_template` calls
    /// `pg_syntax` on the statement it builds for exactly that reason.
    pub(super) fn check_pg(&mut self) {
        let mut found = PgFound::default();
        for f in self.graph.order.clone() {
            let unit = self.graph.unit(f);
            // A file that never imports one has no postgres in it, whatever
            // else it calls `SQL`.
            let (direct, namespaces) = sql_names(unit.program);
            if direct.is_empty() && namespaces.is_empty() {
                continue;
            }
            let mut w = PgWalk {
                file: f,
                base: unit.sym_base,
                sem: &unit.semantic,
                direct,
                namespaces,
                out: &mut found,
            };
            for st in &unit.program.body {
                w.visit_statement(st);
            }
        }
        for c in std::mem::take(&mut found.calls) {
            // One part: the whole statement, wherever the argument's own
            // source says it is. A string with an escape in it is shorter
            // cooked than written, and `pg_span` holds the mapping against
            // the source rather than trusting it.
            let source = self.graph.unit(c.file).source;
            let written = source.get(c.at.start as usize..c.at.end as usize).unwrap_or("");
            let parts = match written.find(c.text.as_str()) {
                Some(off) => vec![(0usize, c.at.start + u32::try_from(off).unwrap_or(0))],
                None => Vec::new(),
            };
            self.pg_syntax(c.file, &c.text, c.at, &parts);
        }
    }

    /// One statement held against postgres's own parser.
    ///
    /// The parser is opened on first use and kept for the whole compilation,
    /// so a program with no postgres in it pays nothing at all for this file.
    ///
    /// `parts` is how a character of the statement is found in the source, and
    /// it is a list because a query's statement is not one piece of the
    /// program's text: `${x}` is `$1` and `${sql(o)}` is a column list, so
    /// what maps is each quasi on its own. A statement written out is one
    /// part covering the whole of it.
    pub(super) fn pg_syntax(&mut self, file: FileId, sql: &str, at: Span, parts: &[(usize, u32)]) {
        if self.pg.is_none() {
            self.pg = Some(pgcheck::Parser::open());
        }
        let Some(Some(p)) = self.pg.as_mut() else { return };
        let Err(e) = p.parse(sql) else { return };
        let span = self.pg_span(file, sql, e.cursor, parts).unwrap_or(at);
        let was = self.file;
        self.file = file;
        self.err(span, format!("postgres: {}", e.message));
        self.file = was;
    }

    /// Where in the source postgres's cursor points.
    ///
    /// It is a *character* position and one-based, which is postgres's own
    /// `cursorpos` and not a byte offset, so it is walked through the
    /// statement rather than added to it. Zero is what postgres answers for an
    /// error it cannot place, and there the whole statement is what the reader
    /// is shown.
    ///
    /// The mapping is held to the source before it is used. A quasi with an
    /// escape in it is shorter cooked than written, so the offset inside it
    /// would be wrong by however many characters the escape saved, and the
    /// test is that the source really does say what the statement says there.
    fn pg_span(
        &self,
        file: FileId,
        sql: &str,
        cursor: usize,
        parts: &[(usize, u32)],
    ) -> Option<Span> {
        let byte = sql.char_indices().nth(cursor.checked_sub(1)?).map(|(i, _)| i)?;
        // The last part that begins at or before the character, which is the
        // piece of source that holds it.
        let (from, source_at) = *parts.iter().rev().find(|(o, _)| *o <= byte)?;
        let source = self.graph.unit(file).source;
        let start = source_at as usize + (byte - from);
        // What the statement says from here, up to the end of the word.
        let word = sql.get(byte..)?;
        let len = word
            .find(|ch: char| !ch.is_alphanumeric() && ch != '_' && ch != '$' && ch != '*')
            .unwrap_or(word.len())
            .max(1);
        if source.get(start..start + len) != word.get(..len) {
            return None;
        }
        Some(Span::new(u32::try_from(start).ok()?, u32::try_from(start + len).ok()?))
    }
}

/// Every postgres connection a file opens and every statement written on one.
struct PgWalk<'x, 'a> {
    file: FileId,
    base: usize,
    sem: &'x Semantic<'a>,
    /// What this file imported `SQL` as, and what it imported the module as.
    direct: Vec<String>,
    namespaces: Vec<String>,
    out: &'x mut PgFound,
}

impl<'a> PgWalk<'_, 'a> {
    fn sym(&self, id: &IdentifierReference<'a>) -> Option<SymbolId> {
        let rid = id.reference_id.get()?;
        let s = self.sem.scoping().get_reference(rid).symbol_id()?;
        Some(SymbolId::from_usize(s.index() + self.base))
    }

    fn bound(&self, name: &BindingIdentifier<'a>) -> Option<SymbolId> {
        Some(SymbolId::from_usize(name.symbol_id.get()?.index() + self.base))
    }
}

impl<'a> Visit<'a> for PgWalk<'_, 'a> {
    fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
        if let (Some(init), BindingPattern::BindingIdentifier(name)) = (&d.init, &d.id) {
            let holds = match init.without_parentheses() {
                Expression::NewExpression(n) => self.new_sql(n),
                // `pool.reserve()` is one of the pool's connections, and every
                // statement written on it is postgres's too.
                Expression::CallExpression(c) => self.reserved(c),
                _ => false,
            };
            if holds {
                if let Some(s) = self.bound(name) {
                    self.out.conns.insert(s);
                }
            }
        }
        walk::walk_variable_declarator(self, d);
    }

    fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
        if let Expression::StaticMemberExpression(m) = &c.callee {
            if let Expression::Identifier(o) = m.object.without_parentheses() {
                let known = self.sym(o).is_some_and(|s| self.out.conns.contains(&s));
                // `pool.begin((tx) => ...)`, whose parameter is the connection
                // the transaction pinned: the statements in the body are as
                // much postgres's as the ones outside it.
                if known && m.property.name == "begin" {
                    if let Some(p) = c.arguments.first().and_then(|a| a.as_expression()) {
                        self.callback_param(p);
                    }
                }
                if known && matches!(m.property.name.as_str(), "exec" | "prepare") {
                    let arg = c.arguments.first().and_then(|a| a.as_expression());
                    if let Some((text, at)) = arg.and_then(written_pg) {
                        self.out.calls.push(PgCall { file: self.file, text, at });
                    }
                }
            }
        }
        walk::walk_call_expression(self, c);
    }
}

impl<'a> PgWalk<'_, 'a> {
    /// `new SQL(...)`, under whichever name this file imported it.
    fn new_sql(&self, n: &NewExpression<'a>) -> bool {
        match &n.callee {
            Expression::Identifier(id) => self.direct.iter().any(|d| d == id.name.as_str()),
            Expression::StaticMemberExpression(m) => {
                let Expression::Identifier(ns) = m.object.without_parentheses() else {
                    return false;
                };
                m.property.name == "SQL"
                    && self.namespaces.iter().any(|d| d == ns.name.as_str())
            }
            _ => false,
        }
    }

    /// `<a connection>.reserve()`.
    fn reserved(&self, c: &CallExpression<'a>) -> bool {
        let Expression::StaticMemberExpression(m) = &c.callee else { return false };
        if m.property.name != "reserve" {
            return false;
        }
        let Expression::Identifier(o) = m.object.without_parentheses() else { return false };
        self.sym(o).is_some_and(|s| self.out.conns.contains(&s))
    }

    /// The one parameter a transaction body takes, which holds a connection.
    fn callback_param(&mut self, e: &Expression<'a>) {
        let params = match e.without_parentheses() {
            Expression::ArrowFunctionExpression(a) => &a.params,
            Expression::FunctionExpression(f) => &f.params,
            _ => return,
        };
        let Some(first) = params.items.first() else { return };
        let BindingPattern::BindingIdentifier(name) = &first.pattern else { return };
        if let Some(s) = self.bound(name) {
            self.out.conns.insert(s);
        }
    }
}



/// The SQL an argument writes out, with the span it wrote it in.
///
/// A string literal and a template with nothing substituted into it, which is
/// what `src/infer/sql.rs` reads and for the same reason: a template with an
/// expression in it is text this compiler does not have. A query written *as*
/// a template is the other shape and is checked where its text is built.
fn written_pg(e: &Expression<'_>) -> Option<(String, Span)> {
    match e.without_parentheses() {
        Expression::StringLiteral(s) => Some((s.value.as_str().to_string(), s.span)),
        Expression::TemplateLiteral(t) if t.expressions.is_empty() => {
            let one = t.quasis.first()?;
            let text = one.value.cooked.as_ref().map(|c| c.as_str().to_string())?;
            Some((text, t.span))
        }
        _ => None,
    }
}
