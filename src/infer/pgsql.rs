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
use super::pgbind;

/// A statement a program wrote out on a postgres connection.
struct PgCall {
    file: FileId,
    /// `exec`, whose text builds the catalogue, or `prepare`, whose text is
    /// resolved against it.
    member: String,
    text: String,
    /// Where the text came from, where that is not the program's own source:
    /// `db.file("./schema.sql")` is read while compiling, so a complaint about
    /// it names the file and the line rather than a span in a `.ts` that does
    /// not hold it.
    from_file: Option<std::path::PathBuf>,
    /// Whether it was written inside a `try`, which takes a `CREATE TABLE` out
    /// of the catalogue for the reason `IF NOT EXISTS` is out of it: both are
    /// how a program says the table may already be there and may not be the
    /// one this line describes. The statement is still parsed; only what it
    /// claims about the schema is dropped.
    guarded: bool,
    /// The argument it was written in, for the position postgres points at.
    at: Span,
    /// The call itself, which is what the row is filed under.
    call: Span,
}

/// Every `SQL` a file opens, every connection one of them handed out, and
/// every statement written on either.
#[derive(Default)]
struct PgFound {
    conns: HashSet<SymbolId>,
    calls: Vec<PgCall>,
    /// A `db.file(...)` whose file is not there, reported where it was
    /// written. It is read while compiling, so it has to be there now rather
    /// than when the program runs, and a program told that early is a program
    /// that does not ship without it.
    missing: Vec<(FileId, Span, String)>,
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
                dir: unit.path.parent().unwrap_or(std::path::Path::new(".")).to_path_buf(),
                guarded: 0,
                out: &mut found,
            };
            for st in &unit.program.body {
                w.visit_statement(st);
            }
        }
        // The second schema source, and for postgres it is the one that
        // matters: a program here connects to a server it did not make, so
        // most of them have no `CREATE TABLE` in their source at all and get
        // nothing from the walk below.
        //
        // **Naming one makes it the schema**, exactly as `src/infer/sql.rs`
        // has it for sqlite: the program's own `exec` is then setup code and
        // contributes nothing to the catalogue, though it is still parsed.
        // Merging the two would make a schema file that mirrors the setup
        // code, which is what one usually is, into a table declared twice.
        //
        // Two keys and not one, because a schema is written in a dialect and
        // a `CREATE TABLE` in sqlite's fed to postgres's parser is a compile
        // error about a program that runs.
        let files = self.graph.config.postgres_schema.clone();
        let named = !files.is_empty();
        for path in files {
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            // A whole file at once, so a statement is checked in the context
            // of the ones before it and the offsets are that file's own. There
            // is no program text to map back to, so what a reader is shown is
            // the path and the line postgres pointed at.
            if let Some(tree) = self.pg_parse_file(&path, &text) {
                self.pg_catalog.apply(&tree);
            }
        }
        for (file, at, why) in std::mem::take(&mut found.missing) {
            let was = self.file;
            self.file = file;
            self.err(
                at,
                format!(
                    "`{why}`. A `.sql` a program names is read while compiling, so it has \
                     to be there now rather than when the program runs"
                ),
            );
            self.file = was;
        }
        // Every statement parsed once, the syntax reported as it goes, and
        // every `CREATE TABLE` applied. The catalogue has to be whole before
        // the first `prepare` is resolved, for the reason `check_sql` runs
        // before the typecheck: the `exec` that makes a table is regularly in
        // another file, or below the query in the same one.
        let mut prepares = Vec::new();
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
            // A `.sql` the program named is parsed as one, so its complaint
            // carries the path and the line rather than a span in a `.ts`
            // that does not hold the text.
            let tree = match &c.from_file {
                Some(at) => self.pg_parse_file(&at.clone(), &c.text),
                None => self.pg_parse(c.file, &c.text, c.at, &parts),
            };
            let Some(tree) = tree else { continue };
            match c.member.as_str() {
                "exec" if named || c.guarded => {}
                "exec" => self.pg_catalog.apply(&tree),
                _ => prepares.push((c, parts, tree)),
            }
        }
        if self.pg_catalog.is_empty() {
            return;
        }
        for (c, parts, tree) in prepares {
            let cols = self.pg_resolve(c.file, &tree, c.at, &parts);
            if let Some(cols) = cols {
                self.a.pg_rows.insert((c.file, c.call.start), cols);
            }
        }
    }

    /// A schema file parsed on its own, with postgres's complaint reported
    /// against the file rather than against any program text.
    ///
    /// A `.sql` is not a unit and has no `FileId`, so the message carries the
    /// path and the position, which is where a reader has to look anyway.
    fn pg_parse_file(&mut self, at: &std::path::Path, text: &str) -> Option<serde_json::Value> {
        if self.pg.is_none() {
            self.pg = Some(pgcheck::Parser::open());
        }
        let Some(Some(p)) = self.pg.as_mut() else { return None };
        match p.parse(text) {
            Ok(tree) => serde_json::from_str(&tree).ok(),
            Err(e) => {
                let (line, col) = at_line(text, e.cursor);
                self.err(
                    Span::new(0, 0),
                    format!("{}:{line}:{col}: postgres: {}", at.display(), e.message),
                );
                None
            }
        }
    }

    /// The statement resolved against the catalogue, and what the binder
    /// refused reported where the tree points.
    pub(super) fn pg_resolve(
        &mut self,
        file: FileId,
        tree: &serde_json::Value,
        at: Span,
        parts: &[(usize, u32)],
    ) -> Option<Vec<pgbind::PgColumn>> {
        match pgbind::resolve(&self.pg_catalog, tree) {
            pgbind::Resolved::Columns(cols) => Some(cols),
            pgbind::Resolved::Error { message, at: byte } => {
                let span = self.pg_span(file, byte, parts).unwrap_or(at);
                let was = self.file;
                self.file = file;
                self.err(span, format!("postgres: {message}"));
                self.file = was;
                None
            }
            pgbind::Resolved::Unknown => None,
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
    pub(super) fn pg_parse(
        &mut self,
        file: FileId,
        sql: &str,
        at: Span,
        parts: &[(usize, u32)],
    ) -> Option<serde_json::Value> {
        if self.pg.is_none() {
            self.pg = Some(pgcheck::Parser::open());
        }
        let Some(Some(p)) = self.pg.as_mut() else { return None };
        let tree = match p.parse(sql) {
            Ok(t) => t,
            Err(e) => {
                // Postgres counts characters and one-based; everything below
                // this line counts bytes and from zero.
                let byte = sql
                    .char_indices()
                    .nth(e.cursor.saturating_sub(1))
                    .map_or(sql.len(), |(i, _)| i);
                let span = e
                    .cursor
                    .checked_sub(1)
                    .and_then(|_| self.pg_span(file, byte, parts))
                    .unwrap_or(at);
                let was = self.file;
                self.file = file;
                self.err(span, format!("postgres: {}", e.message));
                self.file = was;
                return None;
            }
        };
        serde_json::from_str(&tree).ok()
    }

    /// The row a resolved statement answers, laid out.
    ///
    /// A column the binder could not narrow keeps the five-member cell, which
    /// is what every column had before, so a row is narrowed one column at a
    /// time rather than all or nothing.
    pub(super) fn pg_row_of(&mut self, cols: &[pgbind::PgColumn]) -> Option<Ty> {
        if cols.is_empty() {
            return None;
        }
        // Two columns under one name is a shape that cannot hold both, and it
        // is what `SELECT * FROM t JOIN s` is where both have an `id`. Node's
        // record holds the last of them under the one key, so node's record is
        // what this answers: a layout would have to invent which.
        if (1..cols.len()).any(|i| cols[..i].iter().any(|c| c.name == cols[i].name)) {
            return None;
        }
        let cell = Ty::Sum(self.intern_sum(crate::api::pg::output_members()));
        let fields = cols
            .iter()
            .map(|c| {
                let ty = match c.cell {
                    pgbind::PgCell::Any => cell.clone(),
                    pgbind::PgCell::Num => Ty::Num,
                    pgbind::PgCell::Bool => Ty::Bool,
                    pgbind::PgCell::Str => Ty::Str,
                    pgbind::PgCell::Bytes => Ty::TypedArray(crate::ty::Prim::U8),
                    pgbind::PgCell::Date => Ty::Date,
                };
                // `Any` already holds `null`, so only a narrowed column has a
                // choice to make about it.
                let ty = if c.nullable && c.cell != pgbind::PgCell::Any {
                    ty.opt_with(Nullish::NULL)
                } else {
                    ty
                };
                Field { name: c.name.clone(), ty, repr: Repr::F64 }
            })
            .collect();
        Some(Ty::Shape(self.intern_row(fields)))
    }

    /// The row the binder resolved for the `prepare` written at this call.
    pub(super) fn pg_row_ty(&mut self, file: FileId, at: Span) -> Option<Ty> {
        let cols = self.a.pg_rows.get(&(file, at.start))?.clone();
        self.pg_row_of(&cols)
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
    fn pg_span(&self, file: FileId, byte: usize, parts: &[(usize, u32)]) -> Option<Span> {
        // The last part that begins at or before the byte, which is the piece
        // of source that holds it.
        let (from, source_at) = *parts.iter().rev().find(|(o, _)| *o <= byte)?;
        let source = self.graph.unit(file).source;
        let start = source_at as usize + (byte - from);
        // The word the source says is there, which is also the check that the
        // mapping holds: a quasi with an escape in it is shorter cooked than
        // written, and there the whole statement is what the reader is shown.
        let rest = source.get(start..)?;
        let len = rest
            .find(|ch: char| !ch.is_alphanumeric() && ch != '_' && ch != '$' && ch != '*')
            .unwrap_or(rest.len())
            .max(1);
        Some(Span::new(u32::try_from(start).ok()?, u32::try_from(start + len).ok()?))
    }
}

/// Postgres's one-based character position as a line and a column, which is
/// what a file with no `FileId` has to say instead of a span.
fn at_line(text: &str, cursor: usize) -> (usize, usize) {
    let Some(at) = cursor.checked_sub(1) else { return (1, 1) };
    let mut line = 1;
    let mut col = 1;
    for (i, ch) in text.chars().enumerate() {
        if i == at {
            break;
        }
        if ch == '\n' {
            line += 1;
            col = 1;
        } else {
            col += 1;
        }
    }
    (line, col)
}

/// Every postgres connection a file opens and every statement written on one.
struct PgWalk<'x, 'a> {
    file: FileId,
    base: usize,
    sem: &'x Semantic<'a>,
    /// What this file imported `SQL` as, and what it imported the module as.
    direct: Vec<String>,
    namespaces: Vec<String>,
    /// The directory this file is in, which is what a `db.file(...)` path is
    /// relative to: the source that wrote it, rather than wherever the program
    /// happens to run.
    dir: std::path::PathBuf,
    /// How many `try` blocks this is inside.
    guarded: u32,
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
    /// `try { db.exec("CREATE TABLE t (...)") } catch {}` is a program saying
    /// the table may already exist, and one that already exists is one this
    /// line does not describe. It is `IF NOT EXISTS` written the other way,
    /// and a schema this compiler reads wrongly is worse than none.
    fn visit_try_statement(&mut self, t: &TryStatement<'a>) {
        self.guarded += 1;
        walk::walk_try_statement(self, t);
        self.guarded -= 1;
    }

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
                        self.out.calls.push(PgCall {
                            file: self.file,
                            member: m.property.name.as_str().to_string(),
                            text,
                            from_file: None,
                            guarded: self.guarded > 0,
                            at,
                            call: c.span,
                        });
                    }
                }
                // `db.file("./schema.sql")`, whose statements are the file's
                // and are read here for the same reason the lowering reads
                // them: a statement read while compiling is one this can check
                // and one the binder can resolve against.
                if known && m.property.name == "file" {
                    let arg = c.arguments.first().and_then(|a| a.as_expression());
                    if let Some((rel, at)) = arg.and_then(written_pg) {
                        let path = self.dir.join(&rel);
                        match std::fs::read_to_string(&path) {
                            Ok(text) => self.out.calls.push(PgCall {
                                file: self.file,
                                member: "exec".to_string(),
                                text,
                                from_file: Some(path),
                                guarded: self.guarded > 0,
                                at,
                                call: c.span,
                            }),
                            Err(e) => {
                                self.out.missing.push((self.file, at, format!("{rel}: {e}")));
                            }
                        }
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
