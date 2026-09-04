//! Names and types out of a postgres parse tree, against a schema the
//! program's own source carries.
//!
//! This is the half `pg_query_parse` cannot do. A parser has no catalogue, so
//! `SELECT id FROM nosuch` parses clean and `SELECT * FROM t` answers a star;
//! what turns either into a row is a walk over the tree with the program's own
//! `CREATE TABLE` beside it. sqlite gave this for free, being a database
//! rather than a parser, and it is the work postgres charges for having none.
//!
//! **Everything here says nothing rather than guessing.** A table the
//! catalogue has not got, a `FROM` this does not read, a target that is an
//! expression with no name of its own: each answers `Unknown`, and the row
//! stays the hash table with the five-member cell that every postgres client
//! answers for every statement. That is not caution about a half-built binder.
//! A postgres database is a server the program did not make, so the catalogue
//! is *partial by construction*, and the one failure this feature could have
//! that is worse than not having it is a compile error about a program that
//! runs.
//!
//! Two things make the narrowing sound rather than hopeful. A table is in the
//! catalogue only where the program's own source creates it outright, so a
//! `CREATE TABLE IF NOT EXISTS` contributes nothing: the table it names may be
//! older than the source and shaped differently, where a plain `CREATE TABLE`
//! against an existing one is a program that stops at its first statement. And
//! what the compiler predicted is held against what postgres describes, once
//! per `prepare`, so a schema that has drifted stops the program by name
//! rather than reading one column's bytes as another column's type.

use serde_json::Value;

/// What a column is guaranteed to hold, which for postgres is a fact about the
/// type rather than a hint: `Any` is what this could not read and nothing
/// else.
///
/// The four are the four readers `runtime/pg.c` has, and which one a column
/// takes follows from its type alone. That is where postgres is easier than
/// sqlite rather than harder: `ts_pg_col_num` switches on the declared type
/// and reads an `int4` and a `float8` correctly either way, so unlike sqlite's
/// `STRICT INTEGER` against `STRICT REAL` there is no second question and the
/// reader is not part of the row's interning key.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PgCell {
    Any,
    Num,
    Bool,
    Str,
    Bytes,
    /// A `timestamptz`, a `timestamp` or a `date`, read as a `Date`.
    ///
    /// The one narrowing that changes what goes on the wire: the column is
    /// asked for binary, so what arrives is a count of microseconds rather
    /// than whatever `DateStyle` prints, and `ts_pg_pin_columns` is what sets
    /// the format because it is already the place the compiler's prediction
    /// crosses. A `numeric` deliberately stays a `string` beside it: the text
    /// postgres printed is exact and a double is not.
    Date,
}

/// One result column of a statement this resolved.
#[derive(Clone, Debug)]
pub struct PgColumn {
    pub name: String,
    pub cell: PgCell,
    /// Whether `null` stays in the union. A column declared `NOT NULL` leaves
    /// it out, and an outer join anywhere in the statement puts it back for
    /// every column: the right side of one reads null however it was declared,
    /// which is the same measurement `src/infer/sql.rs` carries for sqlite.
    pub nullable: bool,
}

/// What a statement answered, or why it did not.
pub enum Resolved {
    Columns(Vec<PgColumn>),
    /// A name postgres itself would refuse, with the byte offset into the
    /// statement that the tree pointed at.
    Error { message: String, at: usize },
    /// Nothing to say, which is most statements and is never an error.
    Unknown,
}

/// The tables a program's own source creates, by name.
#[derive(Default)]
pub struct PgCatalog {
    tables: std::collections::HashMap<String, Vec<PgColumn>>,
}

impl PgCatalog {
    pub fn is_empty(&self) -> bool {
        self.tables.is_empty()
    }

    /// Every `CREATE TABLE` and `ALTER TABLE ... ADD COLUMN` in one text.
    ///
    /// `DROP` is not applied, for the reason `src/infer/sql.rs` does not apply
    /// it either: doing so in source order would make `create, query, drop`
    /// report a table the program has, and leaving it out makes the catalogue
    /// the union of everything created. A table created twice differently is
    /// caught by the run-time pin rather than here.
    pub fn apply(&mut self, tree: &Value) {
        for stmt in statements(tree) {
            if let Some(c) = stmt.get("CreateStmt") {
                self.create(c);
            } else if let Some(a) = stmt.get("AlterTableStmt") {
                self.alter(a);
            }
        }
    }

    fn create(&mut self, c: &Value) {
        // A table the program may or may not be creating says nothing about
        // what the one in the database looks like. A plain `CREATE TABLE`
        // against an existing table is a program that stops at its first
        // statement, so a program that runs has a table its source describes;
        // `IF NOT EXISTS` is exactly the shape that does not.
        if c.get("if_not_exists").and_then(Value::as_bool) == Some(true) {
            return;
        }
        let Some(name) = c.pointer("/relation/relname").and_then(Value::as_str) else { return };
        // A schema written out is one this does not follow: `public.t` and `t`
        // are the same table only if the search path says so, and the search
        // path is not something the source pins.
        if c.pointer("/relation/schemaname").is_some() {
            return;
        }
        let mut columns = Vec::new();
        for elt in c.get("tableElts").and_then(Value::as_array).into_iter().flatten() {
            // A table constraint rather than a column, which says nothing
            // about what the row holds.
            let Some(def) = elt.get("ColumnDef") else { continue };
            let Some(col) = column_def(def) else { return };
            columns.push(col);
        }
        if columns.is_empty() {
            return;
        }
        self.tables.insert(name.to_string(), columns);
    }

    fn alter(&mut self, a: &Value) {
        let Some(name) = a.pointer("/relation/relname").and_then(Value::as_str) else { return };
        if !self.tables.contains_key(name) {
            return;
        }
        for cmd in a.get("cmds").and_then(Value::as_array).into_iter().flatten() {
            let Some(cmd) = cmd.get("AlterTableCmd") else { continue };
            // Everything but adding a column is a change this does not model,
            // and a table it cannot follow is one it must stop speaking for.
            if cmd.get("subtype").and_then(Value::as_str) != Some("AT_AddColumn") {
                self.tables.remove(name);
                return;
            }
            let Some(def) = cmd.pointer("/def/ColumnDef") else {
                self.tables.remove(name);
                return;
            };
            let Some(col) = column_def(def) else {
                self.tables.remove(name);
                return;
            };
            if let Some(t) = self.tables.get_mut(name) {
                t.push(col);
            }
        }
    }
}

/// One `ColumnDef`: its name, what it holds, and whether it may be absent.
fn column_def(def: &Value) -> Option<PgColumn> {
    let name = def.get("colname").and_then(Value::as_str)?;
    let ty = def.get("typeName")?;
    let mut nullable = true;
    // A primary key is `NOT NULL` and postgres says so itself.
    for c in def.get("constraints").and_then(Value::as_array).into_iter().flatten() {
        let contype = c.pointer("/Constraint/contype").and_then(Value::as_str);
        if matches!(contype, Some("CONSTR_NOTNULL" | "CONSTR_PRIMARY")) {
            nullable = false;
        }
    }
    Some(PgColumn { name: name.to_string(), cell: cell_of(ty), nullable })
}

/// What a declared type reads as.
///
/// The mapping is from the *name* postgres normalised the declaration to, and
/// it has to agree with `runtime/pg.c`'s mapping from the OID: that file asks
/// for binary on seven types and text on everything else, and a column asked
/// for as text arrives as the digits postgres would have printed. So anything
/// not in the binary set is a `string`, which is an answer rather than a
/// guess: a `numeric`, a `timestamptz` and a `uuid` all really do arrive that
/// way, exactly and losslessly.
fn cell_of(ty: &Value) -> PgCell {
    // An array of anything is not one of the seven, so postgres prints it and
    // what arrives is `{1,2,3}`. Reading `integer[]` as a number would be the
    // one way this mapping could go wrong.
    if ty.get("arrayBounds").is_some() {
        return PgCell::Str;
    }
    let names = ty.get("names").and_then(Value::as_array);
    let last = names
        .and_then(|n| n.last())
        .and_then(|n| n.pointer("/String/sval"))
        .and_then(Value::as_str);
    match last {
        Some("int2" | "int4" | "int8" | "oid" | "float4" | "float8") => PgCell::Num,
        Some("bool") => PgCell::Bool,
        Some("bytea") => PgCell::Bytes,
        // `timestamptz` is an instant. `timestamp` and `date` carry no zone at
        // all, and reading them as UTC is the only answer a `Date` can hold;
        // it is written down rather than assumed.
        Some("timestamptz" | "timestamp" | "date") => PgCell::Date,
        // A type with a name at all is one postgres will print for us. A
        // composite, a domain and an enum are all in here and all read as the
        // text postgres wrote, which is what they are.
        Some(_) => PgCell::Str,
        None => PgCell::Any,
    }
}

/// The statements of a parse tree, in order.
fn statements(tree: &Value) -> impl Iterator<Item = &Value> {
    tree.get("stmts")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|s| s.get("stmt"))
}

/// One table in scope, under the name the statement can reach it by.
struct Scope {
    /// The alias where one was written, and the relation's own name where none
    /// was: `FROM people p` is reachable as `p` and not as `people`, which is
    /// postgres's own rule.
    as_name: String,
    columns: Vec<PgColumn>,
}

/// What one statement answers, given the catalogue.
///
/// `Unknown` for anything this does not read, which is deliberately most of
/// SQL: a CTE, a set operation, a subquery in the `FROM`, a function call
/// there, a target list holding an expression with no name of its own. Each of
/// those keeps exactly what a postgres statement had before this file existed.
pub fn resolve(cat: &PgCatalog, tree: &Value) -> Resolved {
    let mut stmts = statements(tree);
    let (Some(one), None) = (stmts.next(), stmts.next()) else {
        // A text holding several statements is what `exec` takes and what a
        // schema is written as. Neither answers a row.
        return Resolved::Unknown;
    };
    if let Some(s) = one.get("SelectStmt") {
        return select(cat, s);
    }
    for (key, list) in
        [("InsertStmt", "returningList"), ("UpdateStmt", "returningList"), ("DeleteStmt", "returningList")]
    {
        let Some(s) = one.get(key) else { continue };
        // No `RETURNING` is no row at all, which is not the same as a row with
        // no fields: node hands an `INSERT` back its own record, and so does
        // this.
        let Some(targets) = s.get(list).and_then(Value::as_array) else {
            return Resolved::Unknown;
        };
        let Some(scope) = one_relation(cat, s.get("relation")) else { return Resolved::Unknown };
        return targets_of(&scope, targets, false);
    }
    Resolved::Unknown
}

fn select(cat: &PgCatalog, s: &Value) -> Resolved {
    // A `UNION`, an `INTERSECT` or an `EXCEPT` answers one set of columns out
    // of two arms, and a `WITH` puts a name in scope that is not a table.
    if s.get("op").and_then(Value::as_str) != Some("SETOP_NONE") {
        return Resolved::Unknown;
    }
    if s.get("withClause").is_some() || s.get("valuesLists").is_some() {
        return Resolved::Unknown;
    }
    let Some(targets) = s.get("targetList").and_then(Value::as_array) else {
        return Resolved::Unknown;
    };
    let mut scope = Vec::new();
    let mut outer = false;
    for item in s.get("fromClause").and_then(Value::as_array).into_iter().flatten() {
        if !from_item(cat, item, &mut scope, &mut outer) {
            return Resolved::Unknown;
        }
    }
    targets_of(&scope, targets, outer)
}

/// The one relation an `INSERT`, `UPDATE` or `DELETE` is against.
fn one_relation(cat: &PgCatalog, relation: Option<&Value>) -> Option<Vec<Scope>> {
    let r = relation?;
    if r.get("schemaname").is_some() {
        return None;
    }
    let name = r.get("relname").and_then(Value::as_str)?;
    let columns = cat.tables.get(name)?.clone();
    let as_name = r
        .pointer("/alias/aliasname")
        .and_then(Value::as_str)
        .unwrap_or(name)
        .to_string();
    Some(vec![Scope { as_name, columns }])
}

/// One item of a `FROM`, which is a table or a tree of joins over them.
///
/// Answers whether it was read at all. A subquery, a function, a `VALUES` and
/// a `LATERAL` all answer no, and the statement then says nothing.
fn from_item(cat: &PgCatalog, item: &Value, out: &mut Vec<Scope>, outer: &mut bool) -> bool {
    if let Some(r) = item.get("RangeVar") {
        let Some(scope) = one_relation(cat, Some(r)) else { return false };
        out.extend(scope);
        return true;
    }
    if let Some(j) = item.get("JoinExpr") {
        // Any outer join anywhere puts `null` back into every column of the
        // statement, which is blunter than postgres is and is the same rule
        // `src/infer/sql.rs` settled on: the side that may be absent is the
        // one a `NOT NULL` says nothing about, and getting it wrong is a
        // program that reads `null` out of a type that excluded it.
        if !matches!(j.get("jointype").and_then(Value::as_str), Some("JOIN_INNER")) {
            *outer = true;
        }
        let (Some(l), Some(r)) = (j.get("larg"), j.get("rarg")) else { return false };
        return from_item(cat, l, out, outer) && from_item(cat, r, out, outer);
    }
    false
}

/// The target list, resolved against what is in scope.
fn targets_of(scope: &[Scope], targets: &[Value], outer: bool) -> Resolved {
    let mut out: Vec<PgColumn> = Vec::new();
    for t in targets {
        let Some(t) = t.get("ResTarget") else { return Resolved::Unknown };
        let named = t.get("name").and_then(Value::as_str);
        let val = t.get("val");
        let refs = val.and_then(|v| v.get("ColumnRef"));
        let Some(r) = refs else {
            // An expression, an aggregate, a cast. Its *name* is postgres's to
            // decide and this will not guess one: `?column?` for some, the
            // function's own name for others, and a rule that got it wrong
            // would read one column's value under another column's name. With
            // an `AS` the program has said what it is called, and only the
            // type is unknown.
            match named {
                Some(n) => {
                    out.push(PgColumn { name: n.to_string(), cell: PgCell::Any, nullable: true });
                    continue;
                }
                None => return Resolved::Unknown,
            }
        };
        let at = r.get("location").and_then(Value::as_u64).unwrap_or(0) as usize;
        let fields: Vec<&Value> =
            r.get("fields").and_then(Value::as_array).into_iter().flatten().collect();
        fn star(f: &Value) -> bool {
            f.get("A_Star").is_some()
        }
        fn word(f: &Value) -> Option<&str> {
            f.pointer("/String/sval").and_then(Value::as_str)
        }
        match fields.as_slice() {
            // `SELECT *`, which is the statement everyone writes first and the
            // whole reason this file is worth having: without a catalogue it
            // is a hash table, and with one it is a record the compiler laid
            // out.
            [f] if star(f) => {
                if scope.is_empty() {
                    return Resolved::Unknown;
                }
                for s in scope {
                    out.extend(s.columns.iter().cloned());
                }
            }
            [q, f] if star(f) => {
                let Some(q) = word(q) else { return Resolved::Unknown };
                let Some(s) = scope.iter().find(|s| s.as_name == q) else {
                    return missing_from(q, at);
                };
                out.extend(s.columns.iter().cloned());
            }
            [f] => {
                let Some(name) = word(f) else { return Resolved::Unknown };
                let mut found: Option<&PgColumn> = None;
                for s in scope {
                    let Some(c) = s.columns.iter().find(|c| c.name == name) else { continue };
                    if found.is_some() {
                        return Resolved::Error {
                            message: format!("column reference \"{name}\" is ambiguous"),
                            at,
                        };
                    }
                    found = Some(c);
                }
                let Some(c) = found else {
                    if scope.is_empty() {
                        return Resolved::Unknown;
                    }
                    return Resolved::Error {
                        message: format!("column \"{name}\" does not exist"),
                        at,
                    };
                };
                out.push(PgColumn { name: named.unwrap_or(name).to_string(), ..c.clone() });
            }
            [q, f] => {
                let (Some(q), Some(name)) = (word(q), word(f)) else {
                    return Resolved::Unknown;
                };
                let Some(s) = scope.iter().find(|s| s.as_name == q) else {
                    return missing_from(q, at);
                };
                let Some(c) = s.columns.iter().find(|c| c.name == name) else {
                    return Resolved::Error {
                        message: format!("column {q}.{name} does not exist"),
                        at,
                    };
                };
                out.push(PgColumn { name: named.unwrap_or(name).to_string(), ..c.clone() });
            }
            // A three-part name is `schema.table.column`, which this does not
            // follow for the reason the catalogue holds no schema.
            _ => return Resolved::Unknown,
        }
    }
    if out.is_empty() {
        return Resolved::Unknown;
    }
    if outer {
        for c in &mut out {
            c.nullable = true;
        }
    }
    Resolved::Columns(out)
}

fn missing_from(q: &str, at: usize) -> Resolved {
    Resolved::Error { message: format!("missing FROM-clause entry for table \"{q}\""), at }
}
