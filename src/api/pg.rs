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

/// What one `${...}` of a query becomes.
///
/// A substitution is a value and never text, which is the whole safety
/// argument; these are the four shapes where the *statement* still has to say
/// something about it, and each keeps that property: what the program wrote
/// goes over as a parameter and what this adds is a fixed number of characters
/// the compiler chose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Frag {
    /// `$n`, which is every ordinary substitution.
    Bind,
    /// `(a, b) VALUES ($n, $n+1)` after an `INSERT INTO t`, which is bun's
    /// `sql(obj)`. The names are the object's own and are known while
    /// compiling, so the text is still a constant.
    Values(Vec<String>),
    /// `a = $n, b = $n+1` after a `SET`, which is the same helper in the shape
    /// an `UPDATE` wants.
    Assign(Vec<String>),
    /// `= ANY($n)` in place of the `IN` that preceded it.
    ///
    /// bun writes `IN ($1, $2, $3)`, whose text grows with the array and is a
    /// different statement for every length. `= ANY($1)` is one parameter, one
    /// statement and one plan whatever the array holds, which is what lets the
    /// prepared statement be kept.
    Any,
    /// The same for a `NOT IN`, which is `<> ALL($n)`.
    NotAny,
}

/// The word a quasi ends on, which is what says what the `${...}` after it is.
///
/// Read from the text the program wrote rather than from the type, because
/// `INSERT INTO t ${sql(o)}` and `UPDATE t SET ${sql(o)}` hand over the same
/// object and want different halves of a statement. bun reads it the same way.
pub fn tail_keyword(q: &str) -> &'static str {
    let words: Vec<String> =
        q.split_whitespace().rev().take(2).map(|w| w.to_ascii_uppercase()).collect();
    match (words.first().map(String::as_str), words.get(1).map(String::as_str)) {
        (Some("IN"), Some("NOT")) => "NOT IN",
        (Some("IN"), _) => "IN",
        (Some("SET"), _) => "SET",
        _ => "",
    }
}

/// The statement a tagged template writes, with its substitutions numbered.
///
/// `sql`SELECT id FROM t WHERE id = ${x}`` is `SELECT id FROM t WHERE id = $1`
/// and one parameter, which is the whole reason the API is a template: the
/// static strings are the statement and the substitutions are the values,
/// separated by the syntax rather than by a parser. A program cannot write an
/// injection into one, because what it interpolates never reaches the text.
pub fn template_sql(quasis: &[String], frags: &[Frag]) -> String {
    let mut out = String::new();
    let mut n = 0usize;
    for (i, q) in quasis.iter().enumerate() {
        if i > 0 {
            match &frags[i - 1] {
                Frag::Bind => {
                    n += 1;
                    out.push('$');
                    out.push_str(&n.to_string());
                }
                Frag::Values(keys) => {
                    out.push('(');
                    out.push_str(&keys.join(", "));
                    out.push_str(") VALUES (");
                    for (k, _) in keys.iter().enumerate() {
                        if k > 0 {
                            out.push_str(", ");
                        }
                        n += 1;
                        out.push('$');
                        out.push_str(&n.to_string());
                    }
                    out.push(')');
                }
                Frag::Assign(keys) => {
                    for (k, key) in keys.iter().enumerate() {
                        if k > 0 {
                            out.push_str(", ");
                        }
                        n += 1;
                        out.push_str(key);
                        out.push_str(" = $");
                        out.push_str(&n.to_string());
                    }
                }
                // The `IN` this replaces is the program's own and is taken
                // back off the text before it: `id IN ${sql(xs)}` is
                // `id = ANY($1)`, which is one statement whatever the array
                // holds where the expansion bun writes is one per length.
                Frag::Any | Frag::NotAny => {
                    let keep = out.trim_end();
                    let cut = match &frags[i - 1] {
                        Frag::NotAny => "NOT IN".len(),
                        _ => "IN".len(),
                    };
                    out.truncate(keep.len() - cut);
                    n += 1;
                    let op = if frags[i - 1] == Frag::NotAny { "<> ALL($" } else { "= ANY($" };
                    out.push_str(op);
                    out.push_str(&n.to_string());
                    out.push(')');
                }
            }
        }
        out.push_str(q);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|p| (*p).to_string()).collect()
    }

    /// The two callers of `template_sql` are the checker and the builder, and
    /// a statement they disagreed about would be a row read under the wrong
    /// names. These are what say they cannot.
    #[test]
    fn what_a_substitution_becomes() {
        assert_eq!(
            template_sql(&q(&["SELECT * FROM t WHERE id = ", ""]), &[Frag::Bind]),
            "SELECT * FROM t WHERE id = $1"
        );
        assert_eq!(
            template_sql(
                &q(&["INSERT INTO t ", ""]),
                &[Frag::Values(vec!["a".into(), "b".into()])]
            ),
            "INSERT INTO t (a, b) VALUES ($1, $2)"
        );
        assert_eq!(
            template_sql(
                &q(&["UPDATE t SET ", " WHERE id = ", ""]),
                &[Frag::Assign(vec!["a".into(), "b".into()]), Frag::Bind]
            ),
            "UPDATE t SET a = $1, b = $2 WHERE id = $3"
        );
        assert_eq!(
            template_sql(&q(&["SELECT * FROM t WHERE id IN ", ""]), &[Frag::Any]),
            "SELECT * FROM t WHERE id = ANY($1)"
        );
        assert_eq!(
            template_sql(&q(&["SELECT * FROM t WHERE id NOT IN ", ""]), &[Frag::NotAny]),
            "SELECT * FROM t WHERE id <> ALL($1)"
        );
    }

    #[test]
    fn which_word_the_text_ended_on() {
        assert_eq!(tail_keyword("UPDATE t SET "), "SET");
        assert_eq!(tail_keyword("SELECT * FROM t WHERE id IN "), "IN");
        assert_eq!(tail_keyword("SELECT * FROM t WHERE id NOT IN "), "NOT IN");
        assert_eq!(tail_keyword("INSERT INTO t "), "");
        assert_eq!(tail_keyword(""), "");
    }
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

/// What `copy` answers: the rows postgres said it took.
fn copied(r: &mut dyn Ret) -> Result<Ty, String> {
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
        // takes one of the pool's connections and holds it for the whole body,
        // because a transaction is several statements that have to reach the
        // same session; that is the whole reason there are two types here.
        //
        // It answers nothing where bun's answers what the body answered. What
        // stops that is `ret_rule_on`'s own rule: a callback whose declared
        // result is `void` is deliberately left unhinted so a rule can read
        // what the body really returned, and a callback that *is* hinted has
        // its result imposed on the body. A transaction wants both halves, and
        // the parameter is the half worth having: without it `tx` is a
        // parameter nothing can infer.
        fn begin((Fn(SqlConn) -> Void)) -> Void =
            Lower::Custom(crate::build::lower::pg::begin);
        // One connection out of the pool, held until the program gives it
        // back. `begin` is the scoped form of the same thing and is the one to
        // reach for: a connection reserved and never released stays out of the
        // pool until the pool closes, there being no finaliser here that runs
        // at a scope's end.
        fn reserve() -> SqlConn = Lower::Rt("ts_pg_reserve", &[Recv]);
        // `COPY t (a, b) FROM STDIN`: the rows straight into the table's
        // pages, with no `Bind`, no plan and no round trip a row. The table
        // and the columns are written out at the call, because a `COPY`
        // statement takes no parameters and the alternative would be a name
        // put into the text.
        rest copy() -> _ from copied = Lower::Custom(crate::build::lower::pg::copy);
        fn close() -> Void = Lower::Rt("ts_pg_close", &[Recv]);
    }

    // The same surface on one connection the program is holding, which is what
    // `reserve` answers and what a transaction body is handed. Every member
    // here is the pool's under the same name and without the borrow: a query
    // written on a connection runs on that connection, which is what a
    // transaction needs and what `begin` exists to give it.
    "SQLConnection.prototype" {
        fn prepare(Str) -> _ from prepared =
            Lower::Custom(crate::build::lower::pg::prepare);
        fn exec(Str) -> Void = Lower::Custom(crate::build::lower::pg::exec);
        rest copy() -> _ from copied = Lower::Custom(crate::build::lower::pg::copy);
        // Declared and not built. A `BEGIN` inside a transaction is not a
        // second transaction in postgres; what bun answers for one is a
        // `SAVEPOINT` and a `ROLLBACK TO`, which is a different lowering from
        // the one above and not this session's. Declared so that a program
        // that writes it is told which member is missing rather than that a
        // connection has no `begin`.
        fn begin((Fn(SqlConn) -> Void)) -> Void = Lower::Todo;
        // Back to the pool. A connection inside a `begin` is released by the
        // lowering on both ways out, so this is `reserve`'s other half and not
        // a transaction's.
        fn release() -> Void = Lower::Rt("ts_pg_release", &[Recv]);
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
