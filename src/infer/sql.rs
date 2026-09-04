//! SQL checked while the program compiles, by the sqlite the program links.
//!
//! sqlx sends the query to a live server and caches what comes back in a
//! `.sqlx` directory, which is what carries the answer to a machine with no
//! database. Neither half is needed here. sqlite is linked into the compiler
//! (`sqlcheck`), and the schema is the program's own `CREATE TABLE`: the one
//! source that cannot be stale, because the program creates the database it
//! then queries. Opening a connection and applying a three-statement schema is
//! 23.3 microseconds and preparing a `SELECT` with a `WHERE` and an `ORDER BY`
//! against it is 1.3.
//!
//! What that buys is three things, in the order they are worth having. Every
//! statement is parsed and bound, so a wrong table, a wrong column, a syntax
//! error and an ambiguous column are compile errors carrying sqlite's own
//! message and the offset it points at. Every statement that prepares has its
//! result column *names*, which `api::sqlite::result_columns` cannot read for
//! a `SELECT *`, a join or an expression, so those rows stop being node's hash
//! table and become records the compiler laid out. And a column of a `STRICT`
//! table has a type sqlite guarantees, so the cell is read with no tag and no
//! box.
//!
//! Nothing here is required of a program. A program with no `CREATE TABLE` in
//! its source, or one whose database is a file this compiler cannot have seen,
//! gets exactly what it got before: names from the text where the token walk
//! can read them, node's record where it cannot, and the five-member cell
//! everywhere.

use oxc_ast_visit::{walk, Visit};

use super::*;

/// What a column of a row is guaranteed to hold.
///
/// `Any` is both `STRICT`'s own escape hatch and everything this cannot say,
/// and they are the same answer: the five-member union a cell has always had.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cell {
    Any,
    Int,
    Real,
    Text,
    Blob,
}

/// One result column of a statement sqlite prepared.
#[derive(Clone, Debug)]
pub struct SqlColumn {
    pub name: String,
    pub cell: Cell,
    /// Whether `null` stays in the union. Only a `STRICT NOT NULL` column read
    /// through a statement with no outer join can leave it out: the right side
    /// of a `LEFT JOIN` reads `SQLITE_NULL` however the column was declared,
    /// which is the measurement that says to take no other nullability from
    /// the schema at all.
    pub nullable: bool,
}

/// A `db.<member>(...)` this pass understood.
struct DbCall {
    db: SymbolId,
    member: String,
    file: FileId,
    /// The statement, where one was written out.
    text: Option<String>,
    /// The argument it was written in, for the offset sqlite points at.
    at: Span,
    /// The call itself, which is what `prepared` reads its answer under.
    call: Span,
}

/// `const db = new DatabaseSync(":memory:")`, and everything the program then
/// does with that name.
#[derive(Default)]
struct Found {
    /// The path each database was opened with, by the binding that holds it.
    opened: HashMap<SymbolId, Option<String>>,
    /// A binding that got out of `db.member(...)`, so what it goes on to do is
    /// not something this pass saw. Being passed to a function is the ordinary
    /// way, and an `exec` inside that function would build a schema this
    /// cannot read: a table missing from it is a compile error about a program
    /// that runs, which is the one outcome worth any amount of conservatism.
    ///
    /// A schema file named in `tsllvm.toml` answers all of it. The schema then
    /// does not come from the source at all, so a `CREATE TABLE` this pass
    /// cannot see cannot make the catalogue wrong, and naming the file is the
    /// assertion that it is the schema.
    escaped: HashSet<SymbolId>,
    /// A binding whose database is not the one any schema describes:
    /// `deserialize` makes it whatever the bytes hold and `loadExtension` may
    /// bring tables of its own. A schema file answers neither, because both
    /// are the program saying the database is something else.
    replaced: HashSet<SymbolId>,
    calls: Vec<DbCall>,
}

impl<'a> Infer<'a> {
    /// Prepare every statement the program writes out, against the schema its
    /// own source carries.
    ///
    /// Syntactic, and before the typecheck rather than inside it: `prepare`'s
    /// result *is* its row, so the schema has to be whole before the first one
    /// is typed, and the `exec` that creates a table is regularly in another
    /// file or below the query in the same one.
    pub(super) fn check_sql(&mut self) {
        let mut found = Found::default();
        for f in self.graph.order.clone() {
            let unit = self.graph.unit(f);
            // A program cannot open one without writing the name, whichever
            // way it imports it, so this is the whole of the test that decides
            // whether the walk below runs at all.
            if !unit.source.contains("DatabaseSync") {
                continue;
            }
            let mut w =
                SqlWalk { file: f, base: unit.sym_base, sem: &unit.semantic, out: &mut found };
            for st in &unit.program.body {
                w.visit_statement(st);
            }
        }
        if found.calls.is_empty() {
            return;
        }
        self.apply_sql(found);
    }

    /// One connection per database, so two of them that both declare a `t` are
    /// two schemas rather than one that contradicts itself.
    fn apply_sql(&mut self, found: Found) {
        let mut dbs: HashMap<SymbolId, sqlcheck::Session> = HashMap::default();
        // The second schema source: a `.sql` file named in `tsllvm.toml`, for
        // the database a program opens rather than creates.
        //
        // **Naming one makes it the schema.** The program's own `CREATE TABLE`
        // is then setup code and is read past, exactly as an `INSERT` already
        // is, and the two are not merged. Merging is the worse rule and it is
        // worth saying why: a schema file usually mirrors the setup code, so
        // the second `CREATE TABLE` of the same name would be `table t already
        // exists`, which this pass reports as the program's own error. That is
        // a compile error about a program that runs, which is what every
        // drop-out in this file exists to avoid.
        // Every file the key named, in the order it named them, which for a
        // directory is name order. Each is applied on its own so that a
        // message points at the file it is about rather than at an offset
        // into a concatenation.
        let schema: Vec<(std::path::PathBuf, String)> = self
            .graph
            .config
            .sqlite_schema
            .clone()
            .into_iter()
            .filter_map(|p| std::fs::read_to_string(&p).ok().map(|text| (p, text)))
            .collect();
        let schema = if schema.is_empty() { None } else { Some(schema) };
        for (sym, path) in &found.opened {
            if found.replaced.contains(sym) {
                continue;
            }
            match &schema {
                // The file is the schema, so which database this is and
                // whether the name escaped no longer decide anything: a
                // `CREATE TABLE` this pass cannot see cannot make the
                // catalogue wrong when the catalogue is not built from the
                // source.
                Some(files) => {
                    let Some(mut s) = sqlcheck::Session::open() else { continue };
                    let mut ok = true;
                    for (at, text) in files {
                        if let Err(e) = s.apply(text) {
                            self.schema_file_error(&at.clone(), &e);
                            ok = false;
                            break;
                        }
                    }
                    if ok {
                        dbs.insert(*sym, s);
                    }
                }
                // The schema is the program's own only where the program makes
                // the database. A file on disk may hold tables no `CREATE`
                // here mentions, and reporting `no such table` about one of
                // those would be a compile error about a program that runs.
                None => {
                    if found.escaped.contains(sym) || path.as_deref() != Some(":memory:") {
                        continue;
                    }
                    if let Some(s) = sqlcheck::Session::open() {
                        dbs.insert(*sym, s);
                    }
                }
            }
        }
        // Every `exec` before any `prepare`, in dependency order, which is the
        // closest thing to the order the program runs them in that a compiler
        // has. A statement out of order fails to apply and takes its whole
        // database out of the set rather than answering wrongly about it.
        let named = schema.is_some();
        for c in &found.calls {
            let Some(db) = dbs.get_mut(&c.db) else { continue };
            match (c.member.as_str(), c.text.as_deref()) {
                // Read past where a schema file has said what the schema is.
                ("exec", Some(_)) if named => {}
                ("exec", Some(sql)) => {
                    if let Err(e) = db.apply(sql) {
                        self.sql_error(c, &e);
                        dbs.remove(&c.db);
                    }
                }
                // A statement calling a function the program registered has to
                // find one, so a stub goes in under the same name.
                ("function" | "aggregate", Some(name)) => {
                    db.stub_function(name, c.member == "aggregate");
                }
                _ => {}
            }
        }
        for c in &found.calls {
            if c.member != "prepare" {
                continue;
            }
            let (Some(db), Some(sql)) = (dbs.get_mut(&c.db), c.text.as_deref()) else { continue };
            match db.prepare(sql) {
                Ok(cols) => {
                    let row = columns_of(&cols, sql);
                    self.a.sql_rows.insert((c.file, c.call.start), row);
                }
                Err(e) => self.sql_error(c, &e),
            }
        }
    }

    /// A schema file that will not apply, which is the person's own error
    /// about the file they named.
    ///
    /// Against the entry rather than against the file, because a `.sql` is not
    /// a unit and has no `FileId`: the message carries the path and sqlite's
    /// own words, which is where a reader has to look anyway.
    fn schema_file_error(&mut self, at: &std::path::Path, e: &sqlcheck::SqlError) {
        let byte = match e.offset {
            Some(off) => format!(" at byte {off}"),
            None => String::new(),
        };
        self.err(Span::new(0, 0), format!("{}{byte}: sqlite: {}", at.display(), e.message));
    }

    /// sqlite's own message, against the statement it is about.
    ///
    /// The offset is where sqlite points, mapped back into the source through
    /// the literal that carries the text: a template with a substitution in it
    /// or a string with an escape has no such mapping, and there the whole
    /// argument is what the reader is shown. `no such table` is the one error
    /// in the set that has no offset at all, `sqlite3_error_offset` answering
    /// -1 for it, and it takes the same span.
    fn sql_error(&mut self, c: &DbCall, e: &sqlcheck::SqlError) {
        let file = self.file;
        self.file = c.file;
        let span = c
            .text
            .as_deref()
            .zip(e.offset)
            .and_then(|(sql, off)| self.sql_span(c, sql, off))
            .unwrap_or(c.at);
        self.err(span, format!("sqlite: {}", e.message));
        self.file = file;
    }

    /// Where in the source a byte offset into the statement is.
    fn sql_span(&self, c: &DbCall, sql: &str, off: usize) -> Option<Span> {
        let source = self.graph.unit(c.file).source;
        let written = source.get(c.at.start as usize..c.at.end as usize)?;
        // The text as the program wrote it, which is the text sqlite read only
        // where nothing was escaped or substituted along the way.
        let at = c.at.start as usize + written.find(sql)? + off;
        let rest = source.get(at..)?;
        let len = rest
            .find(|ch: char| !ch.is_alphanumeric() && ch != '_' && ch != '$' && ch != '*')
            .unwrap_or(rest.len())
            .max(1);
        Some(Span::new(u32::try_from(at).ok()?, u32::try_from(at + len).ok()?))
    }

    /// Whether any statement in the program can be told to read an `INTEGER`
    /// as a `bigint`.
    ///
    /// `setReadBigInts` is a call a program makes after a statement's type is
    /// settled, which is exactly why the cell union names both `number` and
    /// `bigint`. Whole-program compilation can still collapse it: a program
    /// that never writes the name cannot reach the flag, so a `STRICT INTEGER`
    /// column there is a `number` and one read is one call.
    pub(super) fn reads_bigints(&self) -> bool {
        self.graph.order.iter().any(|f| self.graph.unit(*f).source.contains("ReadBigInts"))
    }

    /// The row sqlite described for the `prepare` written at this call.
    ///
    /// The cell each column answers is what `STRICT` guarantees and nothing
    /// else: a `number`, a `string`, a `Uint8Array` or the five-member union,
    /// with `null` in it unless the column is `NOT NULL` and the statement has
    /// no outer join in it.
    pub(super) fn sql_row_ty(&mut self, file: FileId, at: Span) -> Option<Ty> {
        let cols = self.a.sql_rows.get(&(file, at.start))?.clone();
        // An `INSERT` answers no columns at all, and a row with no fields is
        // not what node hands one of those back: it has no row, so it keeps
        // the type a statement whose text says nothing has.
        if cols.is_empty() {
            return None;
        }
        // Two columns under one name is a shape that cannot hold both, and it
        // is what `SELECT * FROM t JOIN s` is when both tables have an `id`.
        // Node's record holds the last of them under the one key, so node's
        // record is what this answers: a layout would have to invent which.
        if (1..cols.len()).any(|i| cols[..i].iter().any(|c| c.name == cols[i].name)) {
            return None;
        }
        let cell = Ty::Sum(self.intern_sum(crate::api::sqlite::output_members()));
        let bigints = self.a.sql_bigints;
        let mut fields = Vec::with_capacity(cols.len());
        let mut cells = Vec::with_capacity(cols.len());
        for c in &cols {
            let ty = match c.cell {
                Cell::Any => cell.clone(),
                // Which of `number` and `bigint` an `INTEGER` is, is a
                // run-time question wherever `setReadBigInts` can be reached,
                // and that call is what the union names both for. A program
                // that never writes the name cannot reach the flag, so there
                // the column is a `number` and the read is one call.
                Cell::Int if bigints => {
                    Ty::Sum(self.intern_sum(vec![Ty::Num, Ty::BigInt]))
                }
                Cell::Int | Cell::Real => Ty::Num,
                Cell::Text => Ty::Str,
                Cell::Blob => Ty::TypedArray(crate::ty::Prim::U8),
            };
            let ty = if c.nullable && c.cell != Cell::Any {
                ty.opt_with(Nullish::NULL)
            } else {
                ty
            };
            fields.push(Field { name: c.name.clone(), ty, repr: Repr::F64 });
            cells.push(c.cell);
        }
        Some(Ty::Shape(self.intern_sql_row(fields, cells)))
    }
}

/// What each result column answers, given what sqlite said about it.
fn columns_of(cols: &[sqlcheck::Column], sql: &str) -> Vec<SqlColumn> {
    // A compound select answers one set of columns out of two arms, and
    // `sqlite3_column_decltype` describes the first of them. Nothing here can
    // hold the second to it, so nothing is narrowed at all.
    let compound = has_word(sql, &["union", "intersect", "except"]);
    // The right side of an outer join reads `SQLITE_NULL` however its column
    // was declared, which `sqlite3_table_column_metadata` does not say:
    // measured, `SELECT s.name FROM t LEFT JOIN s ON t.id = s.id` reports
    // `notnull=1` for a column whose second row is null.
    let outer = has_word(sql, &["left", "right", "full"]);
    cols.iter()
        .map(|c| {
            let cell = match c.kind {
                _ if compound => Cell::Any,
                sqlcheck::Kind::Int => Cell::Int,
                sqlcheck::Kind::Real => Cell::Real,
                sqlcheck::Kind::Text => Cell::Text,
                sqlcheck::Kind::Blob => Cell::Blob,
                sqlcheck::Kind::None | sqlcheck::Kind::Any => Cell::Any,
            };
            SqlColumn { name: c.name.clone(), cell, nullable: !(c.not_null && !outer) }
        })
        .collect()
}

/// Whether the statement uses one of these words, as a word and outside a
/// string literal.
///
/// `true` for a text the token walk cannot read to the end of, because every
/// caller is asking whether to *stop* narrowing: a doubled quote inside a
/// quoted identifier is a statement sqlite takes and this does not, and the
/// safe answer to a question about a keyword is that it might be there.
fn has_word(sql: &str, words: &[&str]) -> bool {
    let Some(got) = crate::api::sqlite::words(sql) else { return true };
    got.iter().any(|w| words.iter().any(|k| w.eq_ignore_ascii_case(k)))
}

/// Every `DatabaseSync` a file opens and everything it then does with one.
struct SqlWalk<'x, 'a> {
    file: FileId,
    base: usize,
    sem: &'x Semantic<'a>,
    out: &'x mut Found,
}

impl<'a> SqlWalk<'_, 'a> {
    fn sym(&self, id: &IdentifierReference<'a>) -> Option<SymbolId> {
        let rid = id.reference_id.get()?;
        let s = self.sem.scoping().get_reference(rid).symbol_id()?;
        Some(SymbolId::from_usize(s.index() + self.base))
    }
}

impl<'a> Visit<'a> for SqlWalk<'_, 'a> {
    fn visit_variable_declarator(&mut self, d: &VariableDeclarator<'a>) {
        if let (Some(init), BindingPattern::BindingIdentifier(name)) = (&d.init, &d.id) {
            if let Expression::NewExpression(n) = init.without_parentheses() {
                if new_database(n) {
                    if let Some(s) = name.symbol_id.get() {
                        let s = SymbolId::from_usize(s.index() + self.base);
                        let path = n
                            .arguments
                            .first()
                            .and_then(|a| a.as_expression())
                            .and_then(|e| written_sql(e))
                            .map(|(text, _)| text);
                        // A name declared twice is one binding this pass can
                        // no longer speak for, so the second one takes it out
                        // rather than replacing the first.
                        if self.out.opened.insert(s, path).is_some() {
                            self.out.escaped.insert(s);
                        }
                    }
                }
            }
        }
        walk::walk_variable_declarator(self, d);
    }

    fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
        if let Expression::StaticMemberExpression(m) = &c.callee {
            if let Expression::Identifier(o) = m.object.without_parentheses() {
                if let Some(db) = self.sym(o) {
                    let member = m.property.name.as_str();
                    let arg = c.arguments.first().and_then(|a| a.as_expression());
                    let written = arg.and_then(|e| written_sql(e));
                    self.out.calls.push(DbCall {
                        db,
                        member: member.to_string(),
                        file: self.file,
                        text: written.as_ref().map(|(t, _)| t.clone()),
                        at: written.map_or(c.span, |(_, s)| s),
                        call: c.span,
                    });
                    // What this pass cannot read, it refuses to speak for. A
                    // schema built somewhere it cannot see is a table missing
                    // from the one here, and a missing table is an error about
                    // a program that runs.
                    if matches!(member, "exec" | "function" | "aggregate")
                        && arg.is_none_or(|e| written_sql(e).is_none())
                    {
                        self.out.escaped.insert(db);
                    }
                    // The database becomes whatever the bytes hold, and an
                    // extension may bring functions and tables of its own.
                    // Neither is answered by a schema file.
                    if matches!(member, "deserialize" | "loadExtension") {
                        self.out.replaced.insert(db);
                    }
                }
            }
        }
        walk::walk_call_expression(self, c);
    }

    /// A name that reaches here is one this pass is not following: `db` on its
    /// own is a value that goes somewhere, where `db.exec(...)` is a call it
    /// has read.
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        if let Some(s) = self.sym(id) {
            self.out.escaped.insert(s);
        }
    }

    /// The object of a member expression is the receiver rather than a value
    /// leaving, so it is not a mention. The property is a name and not a
    /// reference at all.
    fn visit_static_member_expression(&mut self, m: &StaticMemberExpression<'a>) {
        if matches!(m.object.without_parentheses(), Expression::Identifier(_)) {
            return;
        }
        walk::walk_static_member_expression(self, m);
    }
}

/// `new DatabaseSync(...)`, however the name was imported.
fn new_database(n: &NewExpression<'_>) -> bool {
    match &n.callee {
        Expression::Identifier(id) => id.name == "DatabaseSync",
        Expression::StaticMemberExpression(m) => m.property.name == "DatabaseSync",
        _ => false,
    }
}

/// The SQL an argument writes out, with the span it wrote it in.
///
/// A string literal and a template with nothing substituted into it are the
/// two shapes a statement is written in, and the template is the common one:
/// SQL is several lines long and a program writes it between backticks. A
/// template with an expression in it is text this compiler does not have, so
/// it answers `None` and the statement is checked by nobody, exactly as it is
/// today.
fn written_sql(e: &Expression<'_>) -> Option<(String, Span)> {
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
