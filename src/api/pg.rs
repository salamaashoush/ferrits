//! `tsllvm:sql`, postgres over protocol version 3.
//!
//! The surface is this project's own and the row is the argument. A `SELECT`
//! whose column list is written in the source has its arity and its names
//! before the program runs, so `sqlite::result_columns` reads them here, the
//! row becomes a record the compiler laid out, and the reads are a straight
//! line of `ts_pg_col_*` with no name anywhere in them. A statement whose text
//! the compiler cannot read is not refused: it answers a hash table with the
//! same cells in it, which is what every other client does for every
//! statement.
//!
//! `ts_pg_pin_columns` is what makes the fast half sound: postgres is asked
//! once per `prepare` whether it agrees with the prediction, because a
//! prediction that is wrong would otherwise put one column's value under
//! another column's name. It is the same argument `node:sqlite` makes and the
//! same helper one file over.
//!
//! What a column *is* comes from postgres rather than from a guess. `Describe`
//! answers the type of every result column before a row is fetched, so a
//! `text` column is a `string` here and an `int4` is a `number`, with no tag
//! and no box. That is the property sqlite could only give on a `STRICT`
//! table, and postgres gives it on every table there is.

use super::*;

/// What a column can hold where the compiler could not read its type.
///
/// The same five `node:sqlite` names, which is not an accident: a client that
/// answers a different set for the same question would be two surfaces over
/// one idea.
pub fn output_members() -> Vec<Ty> {
    vec![Ty::Null, Ty::Num, Ty::Bool, Ty::Str, Ty::TypedArray(crate::ty::Prim::U8)]
}

/// The row a statement answers, given the column list its text carries.
pub fn row_of(r: &mut dyn Ret, sql: Option<&str>) -> Ty {
    let cell = r.intern_sum(output_members());
    let Some(names) = sql.and_then(crate::api::sqlite::result_columns) else {
        return Ty::Dict(Box::new(cell));
    };
    let fields = names
        .into_iter()
        .map(|name| crate::infer::Field {
            name,
            ty: cell.clone(),
            repr: crate::ty::Repr::F64,
        })
        .collect();
    Ty::Shape(r.intern_row(fields))
}

/// What a `SQLStatement` receiver answers one of.
pub fn row_ty(recv: &Ty) -> Ty {
    match recv.inner() {
        Ty::PgStatement(row) => (**row).clone(),
        _ => Ty::Unknown,
    }
}

/// The statement a tagged template writes, with its substitutions numbered.
///
/// `sql`SELECT id FROM t WHERE id = ${x}`` is `SELECT id FROM t WHERE id = $1`
/// and one parameter, which is the whole reason the API is a template: the
/// static strings are the statement and the substitutions are the values,
/// separated by the syntax rather than by a parser. A program cannot write an
/// injection into one, because what it interpolates never reaches the text.
pub fn template_sql(quasis: &[String]) -> String {
    let mut out = String::new();
    for (i, q) in quasis.iter().enumerate() {
        if i > 0 {
            out.push('$');
            out.push_str(&i.to_string());
        }
        out.push_str(q);
    }
    out
}

fn prepared(r: &mut dyn Ret) -> Result<Ty, String> {
    let sql = r.written_name(0);
    let row = row_of(r, sql.as_deref());
    Ok(Ty::PgStatement(Box::new(row)))
}

fn one_row(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(row_ty(r.recv()).opt())
}

fn many_rows(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(Ty::Array(Box::new(row_ty(r.recv()))))
}

/// What `run` answers, which is the count postgres puts in its
/// `CommandComplete` and nothing else: there is no `lastInsertRowid` here
/// because postgres has no rowid and `RETURNING` is what a program writes
/// instead.
fn changes_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(Ty::Shape(r.intern_shape(vec![crate::infer::Field {
        name: "changes".to_string(),
        ty: Ty::Num,
        repr: crate::ty::Repr::F64,
    }])))
}

members! {
    "SQL.prototype" {
        // The one member whose result is a function of what was written at the
        // call. Everything else about a statement follows from this line.
        fn prepare(Str) -> _ from prepared =
            Lower::Custom(crate::build::lower::pg::prepare);
        // A statement run for its effect, with no parameters and no row. The
        // simple-query path would take several statements at once; this is the
        // extended one, so it is one statement and one round trip.
        fn exec(Str) -> Void = Lower::Custom(crate::build::lower::pg::exec);
        // The body inside a transaction, committed where it returns and
        // rolled back where it throws, which is bun's own shape. The callback
        // takes the connection because bun's takes one; there is no pool yet,
        // so it is this connection.
        //
        // It answers nothing where bun's answers what the body answered. What
        // stops that is `ret_rule_on`'s own rule: a callback whose declared
        // result is `void` is deliberately left unhinted so a rule can read
        // what the body really returned, and a callback that *is* hinted has
        // its result imposed on the body. A transaction wants both halves, and
        // the parameter is the half worth having: without it `tx` is a
        // parameter nothing can infer.
        fn begin((Fn(Sql) -> Void)) -> Void =
            Lower::Custom(crate::build::lower::pg::begin);
        fn close() -> Void = Lower::Rt("ts_pg_close", &[Recv]);
    }

    "SQLStatement.prototype" {
        // The three that answer rows, each `Custom` because each is the binds
        // and the field reads emitted from types the compiler already has, and
        // each takes its arguments as `rest` for the same reason: what may be
        // bound is a union no signature here could spell and every member of
        // it is settled at the call.
        rest run() -> _ from changes_ty = Lower::Custom(crate::build::lower::pg::run);
        // The same statement over an array of rows, with every `Bind` and
        // `Execute` on the wire before any answer is read. `rest` rather than a
        // signature because what a row holds is a tuple this table cannot
        // spell and the lowering reads: 13.10 microseconds a row against 1.91.
        rest runMany() -> _ from changes_ty =
            Lower::Custom(crate::build::lower::pg::run_many);
        rest get() -> _ from one_row = Lower::Custom(crate::build::lower::pg::get);
        rest all() -> _ from many_rows = Lower::Custom(crate::build::lower::pg::all);
        fn close() -> Void = Lower::Rt("ts_pg_stmt_close", &[Recv]);
    }
}
