//! `node:sqlite`.
//!
//! The surface is node's and the row is not. Node hands back
//! `Record<string, SQLOutputValue>` built by a loop over
//! `sqlite3_column_name` with a hash insert per cell, and that loop is 371 of
//! the 424 nanoseconds a row costs there. A `SELECT` whose column list is
//! written in the source has its arity and its names before the program runs,
//! so `result_columns` reads them here, the row becomes a record the compiler
//! laid out, and the reads are a straight line of `sqlite3_column_*` with no
//! name anywhere in them.
//!
//! A statement whose text the compiler cannot read is not refused. It answers
//! node's own type instead, which is the same members over a hash table, and
//! the `Statement`'s own type parameter is what carries the difference.
//!
//! `ts_sqlite_pin_columns` is what makes the fast half sound: sqlite is asked
//! once per `prepare` whether it agrees with the prediction, because a
//! prediction that is wrong would otherwise put one column's value under
//! another column's name.

use std::sync::Arc;
use super::*;

/// What a column can hold, which is node's `SQLOutputValue`.
///
/// A union rather than `unknown`, because two of the five are outside the
/// shapes an `unknown` names: an `INTEGER` too large for a double comes back
/// as a `bigint` and a `BLOB` as a `Uint8Array`, and neither is something
/// `JSON.parse` could ever have produced.
pub fn output_members() -> Vec<Ty> {
    vec![
        Ty::Null,
        Ty::Num,
        Ty::BigInt,
        Ty::Str,
        Ty::TypedArray(crate::ty::Prim::U8),
    ]
}

/// The row a statement answers.
///
/// Three answers, in the order they are asked for. sqlite's own, where the
/// program carries a schema for the database this was prepared on: it has the
/// names for every statement that prepares at all, `SELECT *` and a join
/// included, and the type of a column of a `STRICT` table. Then the token walk
/// below, which reads a written-out column list and knows no schema and no
/// types. Then node's record, which is a hash table and a
/// `sqlite3_column_name` per cell.
pub fn row_of(r: &mut dyn Ret, sql: Option<&str>) -> Ty {
    if let Some(row) = r.sql_row() {
        return row;
    }
    let cell = r.intern_sum(output_members());
    let Some(names) = sql.and_then(result_columns) else {
        return Ty::Dict(Arc::new(cell));
    };
    let fields = names
        .into_iter()
        .map(|name| crate::infer::Field {
            optional: false,
            name,
            ty: cell.clone(),
            repr: crate::ty::Repr::F64,
        })
        .collect();
    Ty::Shape(r.intern_row(fields))
}

/// What a `Statement` receiver answers one of.
pub fn row_ty(recv: &Ty) -> Ty {
    match recv.inner() {
        Ty::Statement(row) => (**row).clone(),
        _ => Ty::Unknown,
    }
}

/// The column names a `SELECT` answers, or `None` where this cannot say.
///
/// Deliberately narrow, and the narrowness is the whole safety argument: what
/// it accepts is a plain `SELECT` whose every result is either an aliased
/// expression or a bare column reference, which is what nearly every statement
/// a program writes out is. Anything else, a `*`, a compound `SELECT`, a CTE,
/// a bare expression whose name would be sqlite's own rendering of the source
/// text, answers `None` and the statement takes node's record instead.
///
/// Guessing wrong here would be a column read under the wrong name, so
/// nothing is guessed: `ts_sqlite_pin_columns` holds the answer against
/// sqlite's own once per `prepare`.
pub fn result_columns(sql: &str) -> Option<Vec<String>> {
    let toks = tokens(sql)?;
    let mut i = 0;
    while matches!(toks.get(i), Some(Tok::Space)) {
        i += 1;
    }
    if !matches!(toks.get(i), Some(Tok::Word(w)) if w.eq_ignore_ascii_case("select")) {
        return None;
    }
    i += 1;

    // `DISTINCT` and `ALL` sit between the keyword and the list and change
    // nothing about the names.
    while let Some(Tok::Space) = toks.get(i) {
        i += 1;
    }
    if let Some(Tok::Word(w)) = toks.get(i)
        && (w.eq_ignore_ascii_case("distinct") || w.eq_ignore_ascii_case("all"))
    {
        i += 1;
    }

    // The select list, up to the `FROM` that ends it or the end of the
    // statement. A keyword at depth zero is what stops it; one inside
    // parentheses belongs to a subquery.
    let mut depth = 0usize;
    let mut items: Vec<Vec<Tok>> = vec![Vec::new()];
    while i < toks.len() {
        match &toks[i] {
            Tok::Open => {
                depth += 1;
                items.last_mut()?.push(toks[i].clone());
            }
            Tok::Close => {
                depth = depth.checked_sub(1)?;
                items.last_mut()?.push(toks[i].clone());
            }
            Tok::Comma if depth == 0 => items.push(Vec::new()),
            // Everything a compound select or a second statement could be.
            // Each would change the names and none of them is worth reading
            // here, so each is a refusal.
            Tok::Semi => return None,
            Tok::Word(w) if depth == 0 && ends_list(w) => break,
            Tok::Word(w)
                if depth == 0
                    && (w.eq_ignore_ascii_case("union")
                        || w.eq_ignore_ascii_case("intersect")
                        || w.eq_ignore_ascii_case("except")) =>
            {
                return None
            }
            t => items.last_mut()?.push(t.clone()),
        }
        i += 1;
    }
    // Whatever follows `FROM` may still carry a compound select, and that
    // would answer the first arm's names rather than these.
    for t in &toks[i..] {
        if let Tok::Word(w) = t
            && (w.eq_ignore_ascii_case("union")
                || w.eq_ignore_ascii_case("intersect")
                || w.eq_ignore_ascii_case("except"))
            {
                return None;
            }
        if matches!(t, Tok::Semi) {
            return None;
        }
    }

    let mut names = Vec::with_capacity(items.len());
    for item in &items {
        names.push(column_name(item)?);
    }
    if names.is_empty() {
        return None;
    }
    Some(names)
}

/// The keywords that end a select list at depth zero.
fn ends_list(w: &str) -> bool {
    ["from", "where", "group", "having", "order", "limit", "window"]
        .iter()
        .any(|k| w.eq_ignore_ascii_case(k))
}

/// What sqlite calls one result column, for the two shapes this reads.
///
/// An explicit alias is the name. A bare column reference is its last
/// component, `t.id` being `id`. Everything else answers `None`, because what
/// sqlite names an unaliased expression is its own rendering of the source
/// text and reproducing that is exactly the guess this exists not to make.
fn column_name(item: &[Tok]) -> Option<String> {
    let body: Vec<&Tok> = item.iter().filter(|t| !matches!(t, Tok::Space)).collect();
    if body.is_empty() {
        return None;
    }
    // `*` needs no test of its own. `SELECT *` and `SELECT t.*` both reach the
    // bare-reference walk below and stop at the star there, and a `*` that is
    // a multiplication belongs to a term whose alias is what names the column.
    // Refusing every item holding one was the wrong test: it took
    // `score * 2 AS doubled`, which has a perfectly good name written on it.
    // `expr AS name`, and `expr name` where the alias is written bare.
    if body.len() >= 2 {
        if let Tok::Word(last) = body[body.len() - 1] {
            let aliased = matches!(body[body.len() - 2], Tok::Word(w) if w.eq_ignore_ascii_case("as"));
            if aliased {
                return quoted_or_plain(last);
            }
            // A bare alias only where what precedes it is a complete term.
            // `a b` is `a AS b` and `a + b` is not; the operator in between is
            // what tells them apart, and a term ending in a word or a closing
            // parenthesis is the only shape this takes.
            if !is_keyword(last)
                && matches!(body[body.len() - 2], Tok::Word(_) | Tok::Close | Tok::Quoted(_))
            {
                return quoted_or_plain(last);
            }
        }
        if let Tok::Quoted(last) = body[body.len() - 1]
            && matches!(body[body.len() - 2], Tok::Word(w) if w.eq_ignore_ascii_case("as"))
        {
            return Some(last.clone());
        }
    }
    // A bare column reference: `id`, `t.id`, `main.t.id`.
    let mut want_name = true;
    let mut last: Option<String> = None;
    for t in &body {
        match t {
            Tok::Word(w) if want_name && !is_keyword(w) => {
                last = Some((*w).clone());
                want_name = false;
            }
            Tok::Quoted(q) if want_name => {
                last = Some(q.clone());
                want_name = false;
            }
            Tok::Dot if !want_name => want_name = true,
            _ => return None,
        }
    }
    if want_name { None } else { last }
}

fn quoted_or_plain(w: &str) -> Option<String> {
    if is_keyword(w) { None } else { Some(w.to_string()) }
}

/// The keywords that can follow a select-list item and are not an alias.
fn is_keyword(w: &str) -> bool {
    [
        "as", "from", "where", "group", "having", "order", "limit", "union", "intersect",
        "except", "and", "or", "not", "is", "in", "like", "between", "collate", "escape",
        "null", "case", "when", "then", "else", "end", "window", "over", "filter",
    ]
    .iter()
    .any(|k| w.eq_ignore_ascii_case(k))
}

/// Every bare word of a statement, outside its string literals and its
/// comments, or `None` for a text this cannot read that far.
///
/// What reads it is the decision about what may be narrowed: a compound select
/// answers one set of columns out of two arms and `sqlite3_column_decltype`
/// describes the first, and the right side of an outer join reads
/// `SQLITE_NULL` however its column was declared. Both are a keyword in the
/// text and neither is anything the column metadata says.
pub fn words(sql: &str) -> Option<Vec<String>> {
    Some(
        tokens(sql)?
            .into_iter()
            .filter_map(|t| match t {
                Tok::Word(w) => Some(w),
                _ => None,
            })
            .collect(),
    )
}

#[derive(Clone, PartialEq)]
enum Tok {
    Word(String),
    /// An identifier written in quotes, brackets or backticks, already
    /// unwrapped: sqlite names the column by what is inside them.
    Quoted(String),
    Open,
    Close,
    Comma,
    Dot,
    Star,
    Semi,
    Space,
    /// Anything else, which is enough to stop `column_name` reading a term as
    /// a bare column reference.
    Other,
}

/// SQL far enough to find the top-level commas and the aliases.
///
/// A string literal, a comment and a quoted identifier are the three things
/// that can hold a comma that is not a separator, so each is recognised and
/// nothing else needs to be.
fn tokens(sql: &str) -> Option<Vec<Tok>> {
    let b = sql.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        match c {
            b' ' | b'\t' | b'\n' | b'\r' => {
                out.push(Tok::Space);
                i += 1;
            }
            b'-' if b.get(i + 1) == Some(&b'-') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
                out.push(Tok::Space);
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                    i += 1;
                }
                if i + 1 >= b.len() {
                    return None;
                }
                i += 2;
                out.push(Tok::Space);
            }
            b'\'' => {
                i += 1;
                while i < b.len() {
                    if b[i] == b'\'' {
                        if b.get(i + 1) == Some(&b'\'') {
                            i += 2;
                            continue;
                        }
                        break;
                    }
                    i += 1;
                }
                if i >= b.len() {
                    return None;
                }
                i += 1;
                out.push(Tok::Other);
            }
            b'"' | b'`' | b'[' => {
                let close = if c == b'[' { b']' } else { c };
                i += 1;
                let start = i;
                while i < b.len() && b[i] != close {
                    i += 1;
                }
                if i >= b.len() {
                    return None;
                }
                let inner = std::str::from_utf8(&b[start..i]).ok()?;
                // A doubled quote inside a quoted identifier is one character
                // of the name, which is a name this declines rather than
                // unescapes: it cannot appear in anything a program would
                // write and getting it wrong is a column read under a name
                // that is not the column's.
                if b.get(i + 1) == Some(&close) {
                    return None;
                }
                out.push(Tok::Quoted(inner.to_string()));
                i += 1;
            }
            b'(' => {
                out.push(Tok::Open);
                i += 1;
            }
            b')' => {
                out.push(Tok::Close);
                i += 1;
            }
            b',' => {
                out.push(Tok::Comma);
                i += 1;
            }
            b'.' => {
                out.push(Tok::Dot);
                i += 1;
            }
            b'*' => {
                out.push(Tok::Star);
                i += 1;
            }
            b';' => {
                out.push(Tok::Semi);
                i += 1;
            }
            _ if c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c >= 0x80 => {
                let start = i;
                while i < b.len()
                    && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'$' || b[i] >= 0x80)
                {
                    i += 1;
                }
                out.push(Tok::Word(std::str::from_utf8(&b[start..i]).ok()?.to_string()));
            }
            _ => {
                out.push(Tok::Other);
                i += 1;
            }
        }
    }
    Some(out)
}

/// What `prepare` answers: a statement carrying the row its text describes.
fn prepared(r: &mut dyn Ret) -> Result<Ty, String> {
    let sql = r.written_name(0);
    let row = row_of(r, sql.as_deref());
    Ok(Ty::Statement(Arc::new(row)))
}

fn one_row(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(row_ty(r.recv()).opt())
}

fn many_rows(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(Ty::Array(Arc::new(row_ty(r.recv()))))
}

fn row_iter(r: &mut dyn Ret) -> Result<Ty, String> {
    // The statement, walked, rather than an iterator over an array that has
    // already been built: the rows are not made until they are asked for,
    // which is the whole of what this member has over `all`.
    Ok(Ty::RowIter(Arc::new(row_ty(r.recv()))))
}

/// What `run` answers: `{ changes, lastInsertRowid }`, both numbers.
///
/// Interned here rather than declared in `api::record`, because that table is
/// what lets the *runtime* build a record and nothing in the runtime builds
/// this one: `run` is on the hot path and its two fields are two stores the
/// emitter writes. A row there would be a C struct nothing constructs.
///
/// Not a null-prototype layout. Node's `run` answers an ordinary object where
/// its `get` answers one without a prototype, which is node's inconsistency
/// rather than this one's and shows in the first `console.log` of either.
pub fn changes_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let field = |name: &str| crate::infer::Field {
        optional: false,
        name: name.to_string(),
        ty: Ty::Num,
        repr: crate::ty::Repr::F64,
    };
    Ok(Ty::Shape(r.intern_shape(vec![field("changes"), field("lastInsertRowid")])))
}

/// What `columns` answers one of, for the same reason.
fn column_meta(r: &mut dyn Ret) -> Result<Ty, String> {
    // A null-prototype record, which is what node hands back here and what
    // `console.log` prints the marker in front of.
    Ok(Ty::Array(Arc::new(record::row_ty(r, "StatementColumn")?)))
}

members! {
    "sqlite" {
        // `backup(source, path, options)`, which is the one asynchronous
        // member of this module: it copies a page at a time so a long copy
        // does not hold the loop.
        opt2 backup(Database, Str, Opts) -> (Promise<Num>) =
            Lower::Custom(crate::build::lower::sqlite::backup);
    }

    // `sqlite.constants`, which is what `setAuthorizer` answers with and what
    // `applyChangeset`'s conflict handler is told. Numbers sqlite fixes, so
    // they are read at compile time rather than through a helper: node's own
    // values, checked against `require("node:sqlite").constants`.
    "sqlite.constants" {
        prop SQLITE_CHANGESET_OMIT() -> Num = Lower::Const(I(0));
        prop SQLITE_CHANGESET_REPLACE() -> Num = Lower::Const(I(1));
        prop SQLITE_CHANGESET_ABORT() -> Num = Lower::Const(I(2));
        prop SQLITE_CHANGESET_DATA() -> Num = Lower::Const(I(1));
        prop SQLITE_CHANGESET_NOTFOUND() -> Num = Lower::Const(I(2));
        prop SQLITE_CHANGESET_CONFLICT() -> Num = Lower::Const(I(3));
        prop SQLITE_CHANGESET_CONSTRAINT() -> Num = Lower::Const(I(4));
        prop SQLITE_CHANGESET_FOREIGN_KEY() -> Num = Lower::Const(I(5));
        prop SQLITE_OK() -> Num = Lower::Const(I(0));
        prop SQLITE_DENY() -> Num = Lower::Const(I(1));
        prop SQLITE_IGNORE() -> Num = Lower::Const(I(2));
        prop SQLITE_CREATE_INDEX() -> Num = Lower::Const(I(1));
        prop SQLITE_CREATE_TABLE() -> Num = Lower::Const(I(2));
        prop SQLITE_CREATE_TEMP_INDEX() -> Num = Lower::Const(I(3));
        prop SQLITE_CREATE_TEMP_TABLE() -> Num = Lower::Const(I(4));
        prop SQLITE_CREATE_TEMP_TRIGGER() -> Num = Lower::Const(I(5));
        prop SQLITE_CREATE_TEMP_VIEW() -> Num = Lower::Const(I(6));
        prop SQLITE_CREATE_TRIGGER() -> Num = Lower::Const(I(7));
        prop SQLITE_CREATE_VIEW() -> Num = Lower::Const(I(8));
        prop SQLITE_DELETE() -> Num = Lower::Const(I(9));
        prop SQLITE_DROP_INDEX() -> Num = Lower::Const(I(10));
        prop SQLITE_DROP_TABLE() -> Num = Lower::Const(I(11));
        prop SQLITE_DROP_TEMP_INDEX() -> Num = Lower::Const(I(12));
        prop SQLITE_DROP_TEMP_TABLE() -> Num = Lower::Const(I(13));
        prop SQLITE_DROP_TEMP_TRIGGER() -> Num = Lower::Const(I(14));
        prop SQLITE_DROP_TEMP_VIEW() -> Num = Lower::Const(I(15));
        prop SQLITE_DROP_TRIGGER() -> Num = Lower::Const(I(16));
        prop SQLITE_DROP_VIEW() -> Num = Lower::Const(I(17));
        prop SQLITE_INSERT() -> Num = Lower::Const(I(18));
        prop SQLITE_PRAGMA() -> Num = Lower::Const(I(19));
        prop SQLITE_READ() -> Num = Lower::Const(I(20));
        prop SQLITE_SELECT() -> Num = Lower::Const(I(21));
        prop SQLITE_TRANSACTION() -> Num = Lower::Const(I(22));
        prop SQLITE_UPDATE() -> Num = Lower::Const(I(23));
        prop SQLITE_ATTACH() -> Num = Lower::Const(I(24));
        prop SQLITE_DETACH() -> Num = Lower::Const(I(25));
        prop SQLITE_ALTER_TABLE() -> Num = Lower::Const(I(26));
        prop SQLITE_REINDEX() -> Num = Lower::Const(I(27));
        prop SQLITE_ANALYZE() -> Num = Lower::Const(I(28));
        prop SQLITE_CREATE_VTABLE() -> Num = Lower::Const(I(29));
        prop SQLITE_DROP_VTABLE() -> Num = Lower::Const(I(30));
        prop SQLITE_FUNCTION() -> Num = Lower::Const(I(31));
        prop SQLITE_SAVEPOINT() -> Num = Lower::Const(I(32));
        prop SQLITE_COPY() -> Num = Lower::Const(I(0));
        prop SQLITE_RECURSIVE() -> Num = Lower::Const(I(33));
    }

    "DatabaseSync.prototype" {
        fn open() -> Void = Lower::Rt("ts_sqlite_db_open", &[Recv]);
        fn close() -> Void = Lower::Rt("ts_sqlite_db_close", &[Recv]);
        fn exec(Str) -> Void = Lower::Rt("ts_sqlite_exec", &[Recv, At(0)]);
        // The one member whose result is a function of what was written at the
        // call. Everything else about a statement follows from this line.
        fn prepare(Str) -> _ from prepared =
            Lower::Custom(crate::build::lower::sqlite::prepare);
        opt0 location(Str) -> (Null<Str>) =
            Lower::Rt("ts_sqlite_db_location", &[Recv, AtOr(0, S("main"))]);
        prop isTransaction() -> Bool = Lower::Rt("ts_sqlite_in_transaction", &[Recv]);

        // A TypeScript closure called from C, which is `registerCallback`
        // pointing the other way and is the one mechanism both halves of this
        // area share. Declared and not built.
        // The callback's arity is what the registration declares, so neither
        // half of this is a signature: `tc_sqlite_function` reads the
        // parameter list where node reads `fn.length`.
        opt2 function(Str, Opts, (Fn(Unknown) -> Unknown)) -> Void =
            Lower::Custom(crate::build::lower::sqlite::function);
        // The accumulator is the program's own type, so neither half of this
        // is a signature either: `tc_sqlite_aggregate` reads `start` for it.
        opt2 aggregate(Str, Opts) -> Void =
            Lower::Custom(crate::build::lower::sqlite::aggregate);
        // Five arguments and a number back, which does not vary with what was
        // written at the call: the one callback here that is a table line.
        fn setAuthorizer((Fn(Num, (Null<Str>), (Null<Str>), (Null<Str>), (Null<Str>)) -> Num))
            -> Void = Lower::Custom(crate::build::lower::sqlite::authorizer);

        // The session extension, which is compiled in: `SQLITE_ENABLE_SESSION`
        // and `SQLITE_ENABLE_PREUPDATE_HOOK` are both set, so what is missing
        // here is the surface and not the library.
        // The session extension, which is compiled in.
        opt0 createSession(Opts) -> Session =
            Lower::Custom(crate::build::lower::sqlite::create_session);
        opt1 applyChangeset(Bytes, Opts) -> Bool =
            Lower::Custom(crate::build::lower::sqlite::apply_changeset);

        fn enableLoadExtension(Bool) -> Void =
            Lower::Rt("ts_sqlite_enable_load_extension", &[Recv, At(0)]);
        // Node's second argument is the entry point, which sqlite defaults
        // from the file name where it is left out.
        opt1 loadExtension(Str, Str) -> Void =
            Lower::Rt("ts_sqlite_load_extension", &[Recv, At(0), AtOr(1, U)]);
        fn enableDefensive(Bool) -> Void =
            Lower::Rt("ts_sqlite_enable_defensive", &[Recv, At(0)]);
        opt0 serialize(Str) -> Bytes =
            Lower::Rt("ts_sqlite_serialize", &[Recv, AtOr(0, S("main"))]);
        opt1 deserialize(Bytes, Str) -> Void =
            Lower::Rt("ts_sqlite_deserialize", &[Recv, AtOr(1, S("main")), At(0)]);
        // node 26's tagged-template store, which is a `prepare` behind a tag
        // function: `db.sql\`SELECT ${id}\`` prepares once and caches. Declared
        // and not built, and what it needs first is the tagged template
        // itself rather than anything here.
        opt0 createTagStore(Num) -> Void = Lower::Todo;
        // SQLite virtual tables (`sqlite3_create_module`), which require dynamic
        // C-to-JS callbacks for virtual table lifecycle and query planning.
        fn createModule(Str, Opts) -> Void = Lower::Todo;
    }

    "StatementSync.prototype" {
        // The four that answer rows. Each is `Custom` because each is the
        // binds and the column reads emitted from types the compiler has, and
        // each takes its arguments as `rest` for the same reason: what may be
        // bound is a union no signature here could spell and every member of
        // it is settled at the call.
        rest run() -> _ from changes_ty =
            Lower::Custom(crate::build::lower::sqlite::run);
        rest get() -> _ from one_row = Lower::Custom(crate::build::lower::sqlite::get);
        rest all() -> _ from many_rows = Lower::Custom(crate::build::lower::sqlite::all);
        rest iterate() -> _ from row_iter =
            Lower::Custom(crate::build::lower::sqlite::iterate);

        fn columns() -> _ from column_meta = Lower::Rt("ts_sqlite_columns", &[Recv, Ops]);

        // `Rt` and not `Value`: both read the statement they are on, and
        // `Value` passes no arguments at all.
        prop sourceSQL() -> Str = Lower::Rt("ts_sqlite_stmt_sql", &[Recv]);
        prop expandedSQL() -> Str = Lower::Rt("ts_sqlite_stmt_expanded", &[Recv]);

        fn setReadBigInts(Bool) -> Void =
            Lower::Rt("ts_sqlite_set_read_bigints", &[Recv, At(0)]);
        // Refused rather than unbuilt. What it asks is that `all` answer an
        // array per row instead of a record, and which of the two a statement
        // answers is its *type* here, settled where the statement was
        // prepared: a call cannot change what a program has already been
        // compiled against. Reading a row positionally is `Object.values` of
        // one, and the row is laid out, so that costs nothing this saves.
        fn setReturnArrays(Bool) -> Void = Lower::Refused(
            "what a statement answers is its type here, settled where it was \
             prepared, and a call cannot change one a program is already compiled \
             against; `Object.values` of a row reads it positionally",
        );
        fn setAllowBareNamedParameters(Bool) -> Void =
            Lower::Rt("ts_sqlite_set_allow_bare", &[Recv, At(0)]);
        fn setAllowUnknownNamedParameters(Bool) -> Void =
            Lower::Rt("ts_sqlite_set_allow_unknown", &[Recv, At(0)]);
        fn close() -> Void = Lower::Rt("ts_sqlite_stmt_close", &[Recv]);

        // What a statement has done, which is `sqlite3_stmt_status` under
        // node's own five names. `StrSet` is what makes a misspelling an
        // error at the call rather than a counter that reads zero.
        opt1 stat((StrSet<StatCounter>), Bool) -> Num =
            Lower::Custom(crate::build::lower::sqlite::stat);
        fn resetStats() -> Void = Lower::Rt("ts_sqlite_reset_stats", &[Recv]);
    }

    "Session.prototype" {
        fn changeset() -> Bytes = Lower::Rt("ts_sqlite_session_changeset", &[Recv]);
        // The same changes carrying only the columns that moved, which is
        // smaller and cannot detect the conflict a changeset would.
        fn patchset() -> Bytes = Lower::Rt("ts_sqlite_session_patchset", &[Recv]);
        fn close() -> Void = Lower::Rt("ts_sqlite_session_close", &[Recv]);
    }
}
