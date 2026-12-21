//! `ferrits:sql`, whose two interesting members are the binds and the row.
//!
//! Both are the same argument `runtime/sqlite.c`'s are, one protocol over. The
//! types of what a program binds are known where it binds them, so
//! `stmt.run(i, name, v)` is three `ts_pg_bind_*` calls and nothing between
//! them. And postgres declares the type of every result column in its
//! `RowDescription`, which `prepare` reads before a row is fetched, so a field
//! read is one `ts_pg_col_*` chosen while compiling with no tag on the value
//! and no box under it.
//!
//! That last part is where postgres is easier than sqlite rather than harder.
//! sqlite is dynamically typed, so a column's declared type is a promise only
//! on a `STRICT` table and the cell is a five-member union everywhere else;
//! postgres types every column and always has.

use std::sync::Arc;
use super::super::*;
use super::Cx;

/// The statement a member was called on, and the row it answers.
fn stmt_of<'a>(b: &Builder<'a>, cx: &Cx<'a>) -> R<(Operand, Ty)> {
    let recv = cx.receiver(b)?;
    let Ty::PgStatement(row) = cx.recv_ty.inner() else {
        return err(
            b.file,
            cx.span,
            format!("`{}` is a statement's, and this is a {}", cx.name(), cx.recv_ty),
        );
    };
    Ok((recv, (**row).clone()))
}

/// How many connections `new SQL(url, { max: n })` asks for.
///
/// Written at the call and read there, which is the same rule
/// `new DatabaseSync`'s five flags follow: what reaches the runtime is a
/// number, so the pool's size is a constant and never a value the program
/// computed. One where nothing says otherwise, so `new SQL(url)` opens one
/// socket and behaves exactly as it did before there was a pool.
///
/// The checker and the builder both read it here, so they cannot disagree
/// about how large a pool a program asked for.
pub fn max_of(e: &Expression<'_>) -> Result<f64, String> {
    let Expression::ObjectExpression(o) = e.without_parentheses() else {
        return Err("`new SQL`'s options are an object written at the call".to_string());
    };
    let mut max = 1.0;
    for p in &o.properties {
        let ObjectPropertyKind::ObjectProperty(p) = p else {
            return Err("`new SQL`'s options are written out, and a spread is not".to_string());
        };
        let Some(name) = p.key.static_name() else {
            return Err("`new SQL`'s options are named, and this key is computed".to_string());
        };
        if name != "max" {
            return Err(format!("`new SQL` has no option `{name}`; `max` is the one it takes"));
        }
        let Expression::NumericLiteral(n) = p.value.without_parentheses() else {
            return Err(
                "`max` is a number written at the call, because it decides how large the \
                 pool is before the program runs"
                    .to_string(),
            );
        };
        if n.value < 1.0 || n.value.fract() != 0.0 {
            return Err(format!("`max` is a whole number of connections and this is {}", n.value));
        }
        max = n.value;
    }
    Ok(max)
}

/// The wait an `async` body does for a connection the pool has not got free.
///
/// Two calls rather than one, because the answer is almost always yes: the
/// test is a load and a compare, and only a body that finds every connection
/// in flight suspends. The loop is not belt and braces. A release settles the
/// promise of whoever has waited longest, and between that settle and this
/// body's own acquire a query that was never waiting may take the connection,
/// so what a woken body does is ask again; the thief releases in its turn,
/// which settles the next head, so no wake is lost.
///
/// A body that cannot suspend emits none of this and is told by name where the
/// pool is full, which is the honest answer: a script has nothing to yield to.
fn wait_for_conn<'a>(
    b: &mut Builder<'a>,
    ready: &'static str,
    wait: &'static str,
    on: &Operand,
    span: Span,
) -> R<()> {
    if !b.body.is_async {
        return Ok(());
    }
    let head = b.fresh();
    let hold = b.fresh();
    let go = b.fresh();
    b.terminate(Term::Goto(head));

    b.start(head);
    let ok = b.rt_call(ready, vec![on.clone()], Ty::Bool, Repr::Int);
    let ok = b.into_temp(ok, Ty::Bool, Repr::Int);
    b.terminate(Term::If { cond: ok, then: go, else_: hold });

    b.start(hold);
    let held = Ty::Promise(Arc::new(Ty::Void));
    let rv = b.rt_call(wait, vec![on.clone()], held.clone(), Repr::F64);
    let p = b.into_temp(rv, held, Repr::F64);
    b.await_one(p, &Ty::Void, Repr::F64, span)?;
    b.terminate(Term::Goto(head));

    b.start(go);
    Ok(())
}

/// One connection back to the pool, which is what both ways out of a
/// transaction end on.
fn release(b: &mut Builder<'_>, conn: &Operand) {
    let call = b.rt_call("ts_pg_release", vec![conn.clone()], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
}

/// `db.prepare(sql)`.
///
/// `Parse` and `Describe` in one round trip, and then, where the column list
/// was readable, the prediction held against what postgres named. That second
/// one is what makes every field read after it positional: it is paid once per
/// statement rather than once per row, and a prediction that was wrong stops
/// the program here rather than answering one column's value under another
/// column's name.
pub fn prepare<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`prepare` needs a statement to prepare");
    };
    let (rv, t, r) = b.expr_as(e, &Ty::Str, Repr::F64)?;
    let sql = b.materialise(rv, t, r);
    let ty = cx.ty.clone();
    // A statement prepared on the pool is a plan: it borrows a connection for
    // each query and is on none between them, which is what stops one from
    // taking the only socket of a pool of one for the rest of the program. One
    // prepared on a connection the program is holding stays there.
    let pool = matches!(cx.recv_ty.inner(), Ty::Sql);
    if pool {
        wait_for_conn(b, "ts_pg_pool_ready", "ts_pg_pool_wait", &recv, cx.span)?;
    }
    let helper = if pool { "ts_pg_prepare" } else { "ts_pg_conn_prepare" };
    let rv = b.rt_call(helper, vec![recv, sql], ty.clone(), Repr::F64);

    let Ty::PgStatement(row) = ty.inner() else { return Ok((rv, ty, Repr::F64)) };
    let row = (**row).clone();
    let stmt = b.into_temp(rv, ty.clone(), Repr::F64);
    pin_columns(b, &stmt, &row)?;
    Ok((RValue::Use(stmt), ty, Repr::F64))
}

/// `sql`SELECT id, name FROM t WHERE id = ${x}``.
///
/// The text is a constant the compiler wrote out, so the statement is prepared
/// once for the whole program and kept on the connection under the interned
/// literal's own address: `ts_pg_prepare_cached`. Preparing it per execution
/// would be postgres's parse and plan per execution, and it put 190
/// microseconds of planning into the `SELECT` this was measured on against a
/// round trip of 18.3.
///
/// What a substitution cannot be is part of the statement. It is a `$n` in the
/// text and a bind beside it, which is what makes an injection unwritable
/// rather than discouraged.
pub fn template<'a>(
    b: &mut Builder<'a>,
    t: &'a TaggedTemplateExpression<'a>,
) -> R<(RValue, Ty, Repr)> {
    let Expression::Identifier(id) = &t.tag else {
        return err(b.file, t.span, "a query's tag has to be a connection");
    };
    let (conn, ct, cr) = b.expr(&t.tag)?;
    // A query written on the pool borrows a connection and gives it back at
    // the `ReadyForQuery` that ends it; one written on a connection the
    // program is holding runs on that connection. Which of the two is the
    // tag's type, which is the whole of what the second type buys.
    let pool = matches!(ct.inner(), Ty::Sql);
    let conn = b.materialise(conn, ct, cr);
    let _ = id;
    let mut quasis = Vec::with_capacity(t.quasi.quasis.len());
    for q in &t.quasi.quasis {
        match q.value.cooked.as_ref() {
            Some(c) => quasis.push(c.as_str().to_string()),
            None => return err(b.file, t.span, "this query has an escape with no cooked form"),
        }
    }
    // The same walk the checker made, and it has to reach the same statement:
    // the row's field names come from that text and a disagreement would read
    // one column under another's name. `api::pg::template_sql` is the one
    // place either of them builds it.
    let mut frags = Vec::with_capacity(t.quasi.expressions.len());
    for (i, e) in t.quasi.expressions.iter().enumerate() {
        frags.push(frag_of(b, e, quasis.get(i).map_or("", String::as_str)));
    }
    let sql = crate::api::pg::template_sql(&quasis, &frags);
    let text = Operand::Const(Const::Str(b.intern(&sql)));
    let rows_ty = b.node_ty(t.node_id());
    let Ty::Array(row) = rows_ty.inner().clone() else {
        return err(b.file, t.span, "a query answers rows");
    };
    let stmt_ty = Ty::PgStatement(Arc::new((*row).clone()));
    if pool {
        wait_for_conn(b, "ts_pg_pool_ready", "ts_pg_pool_wait", &conn, t.span)?;
    }
    // The cache the statement comes out of is one connection's, so two
    // coroutines running this same template hold two connections and find two
    // cursors. A pool-wide cache would have handed both the same one and the
    // second would have walked the first's rows.
    let helper = if pool { "ts_pg_query" } else { "ts_pg_prepare_cached" };
    // Read again at the end of the walk, so the connection outlives the
    // statement the runtime handed back out of its own cache.
    let conn_held = conn.clone();
    let stmt = b.rt_call(helper, vec![conn, text], stmt_ty.clone(), Repr::F64);
    let stmt = b.into_temp(stmt, stmt_ty, Repr::F64);
    // A query was the one shape whose prediction nothing held, because its
    // statement is prepared inside the runtime's own cache rather than at a
    // `prepare` the program wrote. It matters more here than there now that
    // the binder answers a `SELECT *`: the names come from a `CREATE TABLE`
    // in the source and the row is read positionally.
    pin_columns(b, &stmt, &row)?;

    let reset = b.rt_call("ts_pg_bind_reset", vec![stmt.clone()], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(reset));
    for (i, e) in t.quasi.expressions.iter().enumerate() {
        match &frags[i] {
            crate::api::pg::Frag::Bind => bind(b, "a query", t.span, &stmt, e)?,
            crate::api::pg::Frag::Any | crate::api::pg::Frag::NotAny => {
                bind_set(b, t.span, &stmt, e)?
            }
            crate::api::pg::Frag::Values(keys) | crate::api::pg::Frag::Assign(keys) => {
                bind_fields(b, t.span, &stmt, e, &keys.clone())?
            }
        }
    }
    execute(b, &stmt, t.span)?;

    let rows = b.into_temp(
        RValue::Array { elem: (*row).clone(), elem_repr: Repr::F64, items: Vec::new(), on_stack: false },
        rows_ty.clone(),
        Repr::F64,
    );
    let head = b.fresh();
    let body = b.fresh();
    let done = b.fresh();
    b.terminate(Term::Goto(head));

    b.start(head);
    let cond = b.rt_call("ts_pg_step", vec![stmt.clone()], Ty::Bool, Repr::Int);
    let cond = b.into_temp(cond, Ty::Bool, Repr::Int);
    b.terminate(Term::If { cond, then: body, else_: done });

    b.start(body);
    let value = read_row(b, "a query", t.span, &stmt, &row)?;
    let slot = b.slot_temp((*row).clone(), Repr::F64, &rows);
    let call = b.rt_call("ts_array_push_slot", vec![rows.clone()], (*row).clone(), Repr::F64);
    b.emit(StmtKind::Assign(Place::Local(slot), call));
    b.emit(StmtKind::Assign(Place::Cell(slot), RValue::Use(value)));
    b.terminate(Term::Goto(head));

    b.start(done);
    // The connection, still wanted here, and this line is what says so.
    //
    // A cached statement's count is persistent and it does not count the
    // connection that prepared it, which is what breaks the ownership cycle
    // and is written down in `runtime/pg.c`. The consequence is that nothing
    // in the emitted code holds the connection across the query: liveness put
    // its release straight after `ts_pg_query`, because that call was its last
    // read, and every `ts_pg_bind_*`, `ts_pg_execute` and `ts_pg_step` after
    // it reached through the statement into a freed socket. Any program whose
    // last use of a connection is a query, which is most scripts, was a
    // use-after-free; `hello.ts` was not, only because it goes on to use `db`.
    //
    // `done` post-dominates the walk, so a read here keeps the connection live
    // through the whole of it, and Perceus makes it a move rather than a
    // count. It emits nothing.
    b.emit(StmtKind::Eval(RValue::Use(conn_held)));
    Ok((RValue::Use(rows), rows_ty, Repr::F64))
}

/// What one `${...}` of a query becomes, read the way the checker read it.
fn frag_of<'a>(b: &mut Builder<'a>, e: &'a Expression<'a>, before: &str) -> crate::api::pg::Frag {
    use crate::api::pg::Frag;
    let tail = crate::api::pg::tail_keyword(before);
    let Some(inner) = fragment_arg(b, e) else { return Frag::Bind };
    match b.node_ty(inner.node_id()).inner().clone() {
        Ty::Shape(idx) => {
            let keys = b.a.shapes.get(idx as usize).map(|s| s.keys.clone()).unwrap_or_default();
            if tail == "SET" { Frag::Assign(keys) } else { Frag::Values(keys) }
        }
        Ty::Array(_) if tail == "NOT IN" => Frag::NotAny,
        Ty::Array(_) => Frag::Any,
        _ => Frag::Bind,
    }
}

/// The argument of a `sql(x)` written inside a query.
fn fragment_arg<'a>(b: &Builder<'a>, e: &'a Expression<'a>) -> Option<&'a Expression<'a>> {
    let Expression::CallExpression(c) = e.without_parentheses() else { return None };
    let Expression::Identifier(id) = &c.callee else { return None };
    if !matches!(
        b.sym_of_ref(id).map(|s| b.var_ty(s)).as_ref().map(Ty::inner),
        Some(&Ty::Sql | &Ty::SqlConn)
    ) {
        return None;
    }
    c.arguments.first().and_then(|a| a.as_expression())
}

/// An object fragment: one bind per property, in the order the text named
/// them, which is the order the layout enumerates rather than the alphabetical
/// one the fields are stored in.
fn bind_fields<'a>(
    b: &mut Builder<'a>,
    span: Span,
    stmt: &Operand,
    e: &'a Expression<'a>,
    keys: &[String],
) -> R<()> {
    let Some(inner) = fragment_arg(b, e) else {
        return err(b.file, span, "a fragment is `sql(o)`");
    };
    let (rv, ty, repr) = b.expr(inner)?;
    let o = b.materialise(rv, ty.clone(), repr);
    let Ty::Shape(idx) = ty.inner().clone() else {
        return err(b.file, span, "an object fragment needs a layout");
    };
    let Some(shape) = b.a.shapes.get(idx as usize).cloned() else {
        return err(b.file, span, "an object fragment needs a layout");
    };
    b.declared_only("an object fragment's column list", idx, span)?;
    let Some(base) = o.local() else {
        return err(b.file, span, "an object fragment needs a local");
    };
    for key in keys {
        let Some(at) = shape.fields.iter().position(|f| &f.name == key) else {
            return err(b.file, span, format!("this object has no property `{key}`"));
        };
        let f = shape.fields[at].clone();
        let load = RValue::Load(Place::Field {
            base,
            index: at as u32,
            owner: FieldOwner::Shape(idx),
        });
        bind_value(b, "a fragment", span, stmt, load, f.ty, f.repr)?;
    }
    Ok(())
}

/// An array fragment, which crosses as one parameter rather than as a
/// statement per length: postgres reads `{1,2,3}` for an array of any of the
/// types this binds, so `= ANY($1)` is one plan whatever it holds.
fn bind_set<'a>(
    b: &mut Builder<'a>,
    span: Span,
    stmt: &Operand,
    e: &'a Expression<'a>,
) -> R<()> {
    let Some(inner) = fragment_arg(b, e) else {
        return err(b.file, span, "a fragment is `sql(xs)`");
    };
    let (rv, ty, repr) = b.expr(inner)?;
    let Ty::Array(elem) = ty.inner().clone() else {
        return err(b.file, span, format!("an `IN` fragment is an array, and this is a {ty}"));
    };
    let o = b.materialise(rv, ty, repr);
    let helper = match elem.inner() {
        Ty::Num | Ty::NumSet(_) => "ts_pg_bind_nums",
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => "ts_pg_bind_texts",
        other => {
            return err(
                b.file,
                span,
                format!("an `IN` fragment holds numbers or strings, and this holds {other}"),
            )
        }
    };
    let elem_repr = b.a.elem_repr(elem.inner());
    let ints = Operand::Const(Const::Bool(elem_repr == Repr::Int));
    let call = b.rt_call(helper, vec![stmt.clone(), o, ints], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
    Ok(())
}

/// `db.exec(sql)`, through the simple query protocol.
///
/// `Q` rather than the extended one, which is what `exec` is for: the text may
/// hold several statements, none of them takes a parameter, and there is no
/// plan worth keeping. A statement with a parameter is `prepare` or a
/// template.
pub fn exec<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`exec` needs a statement to run");
    };
    let (rv, t, r) = b.expr_as(e, &Ty::Str, Repr::F64)?;
    let sql = b.materialise(rv, t, r);
    let pool = matches!(cx.recv_ty.inner(), Ty::Sql);
    if pool {
        wait_for_conn(b, "ts_pg_pool_ready", "ts_pg_pool_wait", &recv, cx.span)?;
    }
    let helper = if pool { "ts_pg_pool_simple" } else { "ts_pg_simple" };
    let call = b.rt_call(helper, vec![recv, sql], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::F64))
}

/// `pool.listen(channel, cb)`.
///
/// The callback is a closure the runtime keeps and the loop calls, which is
/// what every other event this runtime delivers is: a notification arrives
/// outside any answer, so nothing a query returns could carry it.
pub fn listen<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let Some(chan) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`listen` needs a channel to listen on");
    };
    let Some(cbe) = cx.call.arguments.get(1).and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`listen` needs something to do with a notification");
    };
    let (rv, t, r) = b.expr_as(chan, &Ty::Str, Repr::F64)?;
    let name = b.materialise(rv, t, r);
    let (crv, ct, cr) = b.expr(cbe)?;
    let cb = b.materialise(crv, ct, cr);
    // The connection it takes is out of the pool for good, so an `async` body
    // waits for one here exactly as a query does.
    wait_for_conn(b, "ts_pg_pool_ready", "ts_pg_pool_wait", &recv, cx.span)?;
    let call = b.rt_call("ts_pg_listen", vec![recv, name, cb], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::F64))
}

/// `pool.unlisten(channel)`, which is what lets a program that has stopped
/// listening exit: a watched descriptor is work the loop counts.
pub fn unlisten<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let Some(chan) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`unlisten` needs a channel to stop listening on");
    };
    let (rv, t, r) = b.expr_as(chan, &Ty::Str, Repr::F64)?;
    let name = b.materialise(rv, t, r);
    let call = b.rt_call("ts_pg_unlisten", vec![recv, name], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::F64))
}

/// `db.file(path)`: a `.sql` file, read while compiling and run as a statement.
///
/// bun reads it at run time and this does not, which is a divergence worth
/// stating rather than hiding. `sql` is bun's name and not node's, so nothing
/// obliges this to match it; what decides is that a statement read at run time
/// is a file that has to be deployed beside the binary, is checked by nobody,
/// and can differ from the one the program was compiled against. Read here it
/// travels inside the executable, `src/infer/pgsql.rs` holds it against
/// postgres's own parser, and a `CREATE TABLE` in it is a table the binder
/// knows about.
///
/// So the path is written at the call, exactly as `copy`'s table name is, and
/// it is resolved against the source file that wrote it rather than against
/// wherever the program happens to run.
pub fn file<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let recv = cx.receiver(b)?;
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`file` needs the path of a `.sql` file");
    };
    let path = written_literal(b, cx.call.arguments.first(), cx.span, "a path")?;
    let _ = e;
    let at = b.graph.unit(b.file).path.parent().map(|d| d.join(&path));
    let Some(at) = at else {
        return err(b.file, cx.span, format!("`{path}` has nowhere to be relative to"));
    };
    let text = match std::fs::read_to_string(&at) {
        Ok(t) => t,
        Err(e) => {
            return err(
                b.file,
                cx.span,
                format!("`{path}` could not be read: {e}. It is read while compiling, so it \
                         has to be there now rather than when the program runs"),
            )
        }
    };
    let sql = Operand::Const(Const::Str(b.intern(&text)));
    let pool = matches!(cx.recv_ty.inner(), Ty::Sql);
    if pool {
        wait_for_conn(b, "ts_pg_pool_ready", "ts_pg_pool_wait", &recv, cx.span)?;
    }
    let helper = if pool { "ts_pg_pool_simple" } else { "ts_pg_simple" };
    let call = b.rt_call(helper, vec![recv, sql], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::F64))
}

/// `db.copy(table, columns, rows)`.
///
/// The statement is built here out of a table name and a column list the
/// program wrote out, because a `COPY` takes no parameters at all: what would
/// otherwise be a bind is a name in the text, and a name in the text that came
/// from a value is the injection every other member of this surface makes
/// unwritable. So both are literals or it is a compile error naming which.
///
/// The rows are the array of tuples `runMany` takes, and for the same reason:
/// a tuple says which column is which type, so the fields go over as the
/// straight line of `ts_pg_copy_*` calls the types already decided.
pub fn copy<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let conn = cx.receiver(b)?;
    if cx.call.arguments.len() != 3 {
        return err(b.file, cx.span, "`copy` takes a table, its columns and the rows");
    }
    let table = written_literal(b, cx.call.arguments.first(), cx.span, "a table name")?;
    let columns = written_names(b, cx.call.arguments.get(1), cx.span)?;
    let Some(rows_e) = cx.call.arguments.get(2).and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`copy` needs the rows to write");
    };
    let (rv, ty, repr) = b.expr(rows_e)?;
    let Ty::Array(elem) = ty.inner().clone() else {
        return err(b.file, cx.span, format!("`copy` takes an array of rows, and this is a {ty}"));
    };
    let Ty::Tuple(parts) = elem.inner().clone() else {
        return err(
            b.file,
            cx.span,
            format!(
                "`copy` takes an array of tuples, one per row, so that every column's \
                 type is known where it is written; this is an array of {}",
                b.a.show(elem.inner())
            ),
        );
    };
    if parts.len() != columns.len() {
        return err(
            b.file,
            cx.span,
            format!(
                "`copy` was given {} columns and rows of {} values",
                columns.len(),
                parts.len()
            ),
        );
    }
    let Some(&tshape) = b.a.tuple_shape.get(parts.as_slice()) else {
        return err(b.file, cx.span, "this tuple type has no layout");
    };
    let sql = format!("COPY {table} ({}) FROM STDIN", columns.join(", "));
    let text = Operand::Const(Const::Str(b.intern(&sql)));
    let rows = b.materialise(rv, ty, repr);
    let Some(base) = rows.local() else {
        return err(b.file, cx.span, "`copy` needs the rows in a local");
    };
    // A load written on the pool borrows a connection and is handed it back,
    // because the rows are written to that connection one at a time and the
    // emitted code has to name it. The borrow ends where the load does, which
    // is the `ReadyForQuery` after `CopyDone`.
    let conn = if matches!(cx.recv_ty.inner(), Ty::Sql) {
        wait_for_conn(b, "ts_pg_pool_ready", "ts_pg_pool_wait", &conn, cx.span)?;
        let rv = b.rt_call("ts_pg_pool_copy_begin", vec![conn, text], Ty::SqlConn, Repr::F64);
        b.into_temp(rv, Ty::SqlConn, Repr::F64)
    } else {
        let start = b.rt_call("ts_pg_copy_begin", vec![conn.clone(), text], Ty::Void, Repr::Int);
        b.emit(StmtKind::Eval(start));
        conn
    };

    let len = b.into_temp(RValue::Len(rows), Ty::Num, Repr::Int);
    let i = b.temp(Ty::Num, Repr::Int);
    b.emit(StmtKind::Assign(Place::Local(i), RValue::Use(Operand::Const(Const::Int(0)))));
    let head = b.fresh();
    let body = b.fresh();
    let done = b.fresh();
    b.terminate(Term::Goto(head));

    b.start(head);
    let more = b.into_temp(
        RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(i)), len),
        Ty::Bool,
        Repr::Int,
    );
    b.terminate(Term::If { cond: more, then: body, else_: done });

    b.start(body);
    let row = b.into_temp(
        RValue::Load(Place::Index { base, index: Box::new(Operand::Copy(Place::Local(i))) }),
        elem.inner().clone(),
        Repr::F64,
    );
    let Some(rowl) = row.local() else {
        return err(b.file, cx.span, "`copy` needs a row in a local");
    };
    for (k, part) in parts.iter().enumerate() {
        let load = RValue::Load(Place::Field {
            base: rowl,
            index: k as u32,
            owner: FieldOwner::Tuple(tshape),
        });
        copy_field(b, cx.span, &conn, load, part.clone())?;
    }
    let endrow = b.rt_call("ts_pg_copy_endrow", vec![conn.clone()], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(endrow));
    let next = b.into_temp(
        RValue::Binary(BinOp::Add, Operand::Copy(Place::Local(i)), Operand::Const(Const::Int(1))),
        Ty::Num,
        Repr::Int,
    );
    b.emit(StmtKind::Assign(Place::Local(i), RValue::Use(next)));
    b.terminate(Term::Goto(head));

    b.start(done);
    let count = b.rt_call("ts_pg_copy_end", vec![conn], Ty::Num, Repr::F64);
    let count = b.into_temp(count, Ty::Num, Repr::F64);
    let out = cx.ty.clone();
    let Ty::Shape(shape) = out.inner() else {
        return err(b.file, cx.span, "`copy` answers a record");
    };
    Ok((
        RValue::Object { shape: *shape, fields: vec![count], present: crate::mir::Presence::all(), spread: Vec::new(), on_stack: false },
        out,
        Repr::F64,
    ))
}

/// One value of one row, written the way postgres's text format wants it.
fn copy_field<'a>(
    b: &mut Builder<'a>,
    span: Span,
    conn: &Operand,
    rv: RValue,
    ty: Ty,
) -> R<()> {
    let inner = ty.inner().clone();
    if matches!(inner, Ty::Null | Ty::Undef) {
        let call = b.rt_call("ts_pg_copy_null", vec![conn.clone()], Ty::Void, Repr::Int);
        b.emit(StmtKind::Eval(call));
        return Ok(());
    }
    if ty.nullish().is_some() {
        let o = b.materialise(rv, ty.clone(), Repr::F64);
        let cond = b.is_nullish(o.clone(), &ty);
        let absent = b.fresh();
        let present = b.fresh();
        let join = b.fresh();
        b.terminate(Term::If { cond, then: absent, else_: present });
        b.start(absent);
        let call = b.rt_call("ts_pg_copy_null", vec![conn.clone()], Ty::Void, Repr::Int);
        b.emit(StmtKind::Eval(call));
        b.terminate(Term::Goto(join));
        b.start(present);
        let (narrowed, _, _) = b.convert(RValue::Use(o), ty, Repr::F64, &inner, Repr::F64);
        copy_present(b, span, conn, narrowed, inner)?;
        b.terminate(Term::Goto(join));
        b.start(join);
        return Ok(());
    }
    copy_present(b, span, conn, rv, inner)
}

fn copy_present<'a>(
    b: &mut Builder<'a>,
    span: Span,
    conn: &Operand,
    rv: RValue,
    inner: Ty,
) -> R<()> {
    let o = b.materialise(rv, inner.clone(), Repr::F64);
    let (helper, value) = match &inner {
        Ty::Num | Ty::NumSet(_) => ("ts_pg_copy_num", o),
        Ty::Bool | Ty::BoolLit(_) => ("ts_pg_copy_bool", o),
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => ("ts_pg_copy_text", o),
        other => {
            return err(
                b.file,
                span,
                format!("`copy` writes a null, a number, a boolean or a string, not a {other}"),
            )
        }
    };
    let call = b.rt_call(helper, vec![conn.clone(), value], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
    Ok(())
}

/// A string written out at the call, which a name in a statement has to be.
fn written_literal<'a>(
    b: &Builder<'a>,
    a: Option<&'a oxc_ast::ast::Argument<'a>>,
    span: Span,
    what: &str,
) -> R<String> {
    match a.and_then(|a| a.as_expression()).map(Expression::without_parentheses) {
        Some(Expression::StringLiteral(s)) => Ok(s.value.as_str().to_string()),
        _ => err(
            b.file,
            span,
            format!(
                "`copy` needs {what} written out at the call: a `COPY` takes no \
                 parameters, so a name that came from a value would go into the \
                 statement itself"
            ),
        ),
    }
}

/// The column list, which is an array of strings written out at the call.
fn written_names<'a>(
    b: &Builder<'a>,
    a: Option<&'a oxc_ast::ast::Argument<'a>>,
    span: Span,
) -> R<Vec<String>> {
    let Some(Expression::ArrayExpression(arr)) =
        a.and_then(|a| a.as_expression()).map(Expression::without_parentheses)
    else {
        return err(b.file, span, "`copy` needs its column names written out as an array");
    };
    let mut out = Vec::with_capacity(arr.elements.len());
    for e in &arr.elements {
        match e.as_expression().map(Expression::without_parentheses) {
            Some(Expression::StringLiteral(s)) => out.push(s.value.as_str().to_string()),
            _ => return err(b.file, span, "every column name has to be written out at the call"),
        }
    }
    if out.is_empty() {
        return err(b.file, span, "`copy` needs at least one column");
    }
    Ok(out)
}

/// `db.begin(fn)`: the body inside a transaction, committed if it returns and
/// rolled back if it throws.
///
/// The rollback is a landing pad of this lowering's own, which is what a `try`
/// around the call would have built and is why `begin` is a member rather than
/// a function somebody writes: a transaction that does not roll back on the
/// way out is worse than none. `catches` is inherited rather than set, because
/// the unwinder decides per frame in its first pass whether to stop at all and
/// a pad that says only `cleanup` is passed straight over.
pub fn begin<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let conn = cx.receiver(b)?;
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`begin` needs a body to run in the transaction");
    };
    let (crv, ct, cr) = b.expr(e)?;
    let Ty::Fn(f) = ct.inner().clone() else {
        return err(
            b.file,
            cx.span,
            format!("`begin` takes a function and this is a {}", ct),
        );
    };
    let cb = b.materialise(crv, ct, cr);
    // One of the pool's connections, pinned for the whole body. A transaction
    // is several statements that have to reach the same session, so it cannot
    // be a query that borrows and gives back per statement; that is what the
    // second type is for and why the callback is handed a `SQLConnection`.
    //
    // The release is emitted here rather than left to `runtime/pg.c`, and that
    // is the one place it has to be: what a conversation ends is in C because
    // C knows where one ends, and a transaction ends where the program's own
    // body does.
    wait_for_conn(b, "ts_pg_pool_ready", "ts_pg_pool_wait", &conn, cx.span)?;
    let held = b.rt_call("ts_pg_reserve", vec![conn], Ty::SqlConn, Repr::F64);
    let conn = b.into_temp(held, Ty::SqlConn, Repr::F64);
    simple(b, &conn, "BEGIN");
    let pad = b.fresh();
    let join = b.fresh();
    // The pad takes the exception rather than passing it on, which is what
    // `using`'s disposal does and for the mechanical reason it does: a landing
    // pad is entered by the unwinder and never by a branch, so a cleanup that
    // jumped into the enclosing pad would be IR the verifier refuses. What
    // leaves here is a throw of what was caught, which reaches the same
    // handler by the ordinary route.
    b.body.blocks[pad as usize].catches = true;
    b.unwind.push(pad);
    // The connection is what bun's callback takes, and here it is the one this
    // transaction pinned: every statement in the body reaches the session the
    // `BEGIN` opened, which is what a transaction means.
    let args = if f.params.is_empty() { Vec::new() } else { vec![conn.clone()] };
    let n = args.len();
    let call = b.closure_call(Callee::Closure(cb), args, n, f.ret.clone(), Repr::F64);
    b.emit(StmtKind::Eval(call));
    b.unwind.pop();
    simple(b, &conn, "COMMIT");
    release(b, &conn);
    b.terminate(Term::Goto(join));

    b.start(pad);
    simple(b, &conn, "ROLLBACK");
    release(b, &conn);
    let exc = b.rt_call("ts_current_exc_unknown", vec![], Ty::Unknown, Repr::F64);
    let exc = b.into_temp(exc, Ty::Unknown, Repr::F64);
    let unwind = b.catch_target();
    b.terminate(Term::Throw { value: exc, unwind });
    b.stop();

    b.start(join);
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::F64))
}

/// `conn.begin(cb)` on an already-held `SQLConnection`.
///
/// Starts a transaction when idle or a savepoint when already inside a
/// transaction block, commits or releases on normal return, and rolls back on
/// unwind without releasing the connection back to the pool.
pub fn conn_begin<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let conn = cx.receiver(b)?;
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`begin` needs a body to run in the transaction");
    };
    let (crv, ct, cr) = b.expr(e)?;
    let Ty::Fn(f) = ct.inner().clone() else {
        return err(
            b.file,
            cx.span,
            format!("`begin` takes a function and this is a {}", ct),
        );
    };
    let cb = b.materialise(crv, ct, cr);
    let sp = b.rt_call("ts_pg_conn_begin", vec![conn.clone()], Ty::Num, Repr::Int);
    let sp = b.into_temp(sp, Ty::Num, Repr::Int);
    let pad = b.fresh();
    let join = b.fresh();
    b.body.blocks[pad as usize].catches = true;
    b.unwind.push(pad);
    let args = if f.params.is_empty() { Vec::new() } else { vec![conn.clone()] };
    let n = args.len();
    let call = b.closure_call(Callee::Closure(cb), args, n, f.ret.clone(), Repr::F64);
    b.emit(StmtKind::Eval(call));
    b.unwind.pop();
    let commit = b.rt_call("ts_pg_conn_commit", vec![conn.clone(), sp.clone()], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(commit));
    b.terminate(Term::Goto(join));

    b.start(pad);
    let rollback = b.rt_call("ts_pg_conn_rollback", vec![conn, sp], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(rollback));
    let exc = b.rt_call("ts_current_exc_unknown", vec![], Ty::Unknown, Repr::F64);
    let exc = b.into_temp(exc, Ty::Unknown, Repr::F64);
    let unwind = b.catch_target();
    b.terminate(Term::Throw { value: exc, unwind });
    b.stop();

    b.start(join);
    Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::F64))
}

/// One word of transaction control, through the simple query protocol.
fn simple(b: &mut Builder<'_>, conn: &Operand, sql: &str) {
    let text = Operand::Const(Const::Str(b.intern(sql)));
    let call = b.rt_call("ts_pg_simple", vec![conn.clone(), text], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(call));
}

/// One bind, from the type the compiler already has.
///
/// Every parameter goes over as text and that is deliberate: postgres casts a
/// text parameter from the type it declared for that position, which
/// `Describe` already told the runtime, where a binary parameter has to match
/// that type's wire form exactly. The saving would be a few bytes on the way
/// out and the cost would be a table of every type postgres has.
fn bind<'a>(
    b: &mut Builder<'a>,
    what: &str,
    span: Span,
    stmt: &Operand,
    e: &'a Expression<'a>,
) -> R<()> {
    let (rv, ty, repr) = b.expr(e)?;
    bind_value(b, what, span, stmt, rv, ty, repr)
}

/// The same, for a value already built: an element of a row `runMany` walks.
///
/// A type that admits `null` is tested for it rather than bound as though it
/// were there. That test is not optional: `ts_str_flatten` of the singleton a
/// `string | null` holds when it is absent reads a header that is not there,
/// and what a program gets is a segmentation fault rather than an error.
fn bind_value<'a>(
    b: &mut Builder<'a>,
    what: &str,
    span: Span,
    stmt: &Operand,
    rv: RValue,
    ty: Ty,
    repr: Repr,
) -> R<()> {
    let inner = ty.inner().clone();
    if matches!(inner, Ty::Null | Ty::Undef) {
        let rv = b.rt_call("ts_pg_bind_null", vec![stmt.clone()], Ty::Void, Repr::Int);
        b.emit(StmtKind::Eval(rv));
        return Ok(());
    }
    if ty.nullish().is_some() {
        let o = b.materialise(rv, ty.clone(), repr);
        let cond = b.is_nullish(o.clone(), &ty);
        let absent = b.fresh();
        let present = b.fresh();
        let join = b.fresh();
        b.terminate(Term::If { cond, then: absent, else_: present });
        b.start(absent);
        let call = b.rt_call("ts_pg_bind_null", vec![stmt.clone()], Ty::Void, Repr::Int);
        b.emit(StmtKind::Eval(call));
        b.terminate(Term::Goto(join));
        b.start(present);
        let (narrowed, _, _) = b.convert(RValue::Use(o), ty, repr, &inner, repr);
        bind_present(b, what, span, stmt, narrowed, inner, repr)?;
        b.terminate(Term::Goto(join));
        b.start(join);
        return Ok(());
    }
    bind_present(b, what, span, stmt, rv, inner, repr)
}

/// One bind of a value that is there.
fn bind_present<'a>(
    b: &mut Builder<'a>,
    what: &str,
    span: Span,
    stmt: &Operand,
    rv: RValue,
    inner: Ty,
    repr: Repr,
) -> R<()> {
    let o = b.materialise(rv, inner.clone(), repr);
    let (helper, value) = match &inner {
        Ty::Num | Ty::NumSet(_) => {
            let helper = if repr == Repr::Int { "ts_pg_bind_int" } else { "ts_pg_bind_double" };
            (helper, b.coerce(o, inner.clone(), repr, Repr::F64))
        }
        Ty::Bool | Ty::BoolLit(_) => ("ts_pg_bind_bool", o),
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => ("ts_pg_bind_text", o),
        Ty::TypedArray(_) => ("ts_pg_bind_bytes", o),
        other => {
            return err(
                b.file,
                span,
                format!(
                    "{what} binds a null, a number, a boolean, a string or bytes, and this \
                     argument is a {other}"
                ),
            )
        }
    };
    let rv = b.rt_call(helper, vec![stmt.clone(), value], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(rv));
    Ok(())
}

/// The parameters written at the call, in order, and then the Bind.
fn bind_all<'a>(b: &mut Builder<'a>, cx: &Cx<'a>, stmt: &Operand) -> R<()> {
    let reset = b.rt_call("ts_pg_bind_reset", vec![stmt.clone()], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(reset));
    for a in &cx.call.arguments {
        let Some(e) = a.as_expression() else {
            return err(b.file, cx.span, "a parameter has to be written out at the call");
        };
        bind(b, &format!("`{}`", cx.name()), cx.span, stmt, e)?;
    }
    execute(b, stmt, cx.span)
}

/// The round trip, which is where a query spends its time and where the loop
/// would otherwise stand still.
///
/// In a body that can suspend it goes to the pool and this awaits it, so the
/// loop keeps turning; anywhere else it blocks on its caller, which is what a
/// script wants and what `node:sqlite` does throughout. Both leave the whole
/// answer in the buffer, so the row reads after this one are the same emitted
/// straight line either way and neither touches the socket.
///
/// One expression, two shapes, and the program writes neither: `await` on a
/// query is legal and answers the rows before this and after it, because
/// `await` of a value is the value.
fn execute<'a>(b: &mut Builder<'a>, stmt: &Operand, span: Span) -> R<()> {
    if !b.body.is_async {
        let run = b.rt_call("ts_pg_execute", vec![stmt.clone()], Ty::Void, Repr::Int);
        b.emit(StmtKind::Eval(run));
        return Ok(());
    }
    // Last thing before the write, so that nothing suspends between the test
    // and the borrow and the connection this waited for cannot be taken in
    // between. A statement that is a connection's own answers ready always,
    // which is what a template does: it has already borrowed.
    wait_for_conn(b, "ts_pg_stmt_ready", "ts_pg_stmt_wait", stmt, span)?;
    let held = Ty::Promise(Arc::new(Ty::Void));
    let rv = b.rt_call("ts_pg_execute_async", vec![stmt.clone()], held.clone(), Repr::F64);
    let p = b.into_temp(rv, held, Repr::F64);
    b.await_one(p, &Ty::Void, Repr::F64, span)?;
    Ok(())
}

/// One field of the current row.
///
/// A `null` test and then the cell, which is the five-member union every
/// column has until the schema is read while compiling. Postgres has already
/// declared the type of every result column, so which of the four readers this
/// is, is a fact rather than a guess about the bytes: `ts_pg_col_kind` answers
/// it from the `RowDescription` and not from the value.
///
/// What is not here yet is the narrowed field, where the type comes from the
/// schema and the reader is settled while compiling with no test at all. That
/// is `src/infer/sql.rs` with a postgres backend, and `NEXT-POSTGRES.md` says
/// what it takes; the shape it lands in is `read_cell` with the branch folded
/// away, exactly as `lower::sqlite::read_narrow` is.
fn read_field<'a>(b: &mut Builder<'a>, stmt: &Operand, at: Operand, want: &Ty) -> R<Operand> {
    // A `Date` is two calls rather than one, which is why it is not in
    // `reader_of`: the runtime answers the instant and the object is built
    // here, out of the same `ts_date_new` a program's own `new Date(ms)` uses.
    if matches!(want.inner(), Ty::Date) {
        return read_date(b, stmt, at, want);
    }
    let narrow = reader_of(want);
    // A column the binder narrowed and the schema declared `NOT NULL` is one
    // load and nothing else: no `ts_pg_col_is_null`, no `ts_pg_col_kind`, and
    // no box under the value. That is the whole of what reading the schema
    // while compiling buys a row, and it is why this branch is first.
    if let Some((helper, ty)) = narrow.clone()
        && want.nullish().is_none()
    {
        let repr = if ty == Ty::Bool { Repr::Int } else { Repr::F64 };
        let rv = b.rt_call(helper, vec![stmt.clone(), at], ty.clone(), repr);
        let (rv, _, _) = b.convert(rv, ty, repr, want, Repr::F64);
        return Ok(b.into_temp(rv, want.clone(), Repr::F64));
    }
    let out = b.temp(want.clone(), Repr::F64);
    let join = b.fresh();
    let null =
        b.rt_call("ts_pg_col_is_null", vec![stmt.clone(), at.clone()], Ty::Bool, Repr::Int);
    let null = b.into_temp(null, Ty::Bool, Repr::Int);
    let absent = b.fresh();
    let present = b.fresh();
    b.terminate(Term::If { cond: null, then: absent, else_: present });
    b.start(absent);
    let (rv, _, _) =
        b.convert(RValue::Use(Operand::Const(Const::Null)), Ty::Null, Repr::F64, want, Repr::F64);
    b.emit(StmtKind::Assign(Place::Local(out), rv));
    b.terminate(Term::Goto(join));
    b.start(present);
    // The same read, past the `null` the column may still hold.
    if let Some((helper, ty)) = narrow {
        let repr = if ty == Ty::Bool { Repr::Int } else { Repr::F64 };
        let rv = b.rt_call(helper, vec![stmt.clone(), at], ty.clone(), repr);
        let (rv, _, _) = b.convert(rv, ty, repr, want, Repr::F64);
        b.emit(StmtKind::Assign(Place::Local(out), rv));
        b.terminate(Term::Goto(join));
        b.start(join);
        return Ok(Operand::Copy(Place::Local(out)));
    }
    read_cell(b, stmt, at, want, out, join)
}

/// A timestamp column, as the `Date` the binder said it is.
///
/// Two calls: the milliseconds out of the binary form postgres was asked for,
/// and the object a program would have built itself. A column that may be
/// absent still costs the `null` test; one declared `NOT NULL` is the two
/// calls and nothing else.
fn read_date<'a>(
    b: &mut Builder<'a>,
    stmt: &Operand,
    at: Operand,
    want: &Ty,
) -> R<Operand> {
    let build = |b: &mut Builder<'a>, at: Operand| {
        let ms = b.rt_call("ts_pg_col_date", vec![stmt.clone(), at], Ty::Num, Repr::F64);
        let ms = b.into_temp(ms, Ty::Num, Repr::F64);
        b.rt_call("ts_date_new", vec![ms], Ty::Date, Repr::F64)
    };
    if want.nullish().is_none() {
        let rv = build(b, at);
        let (rv, _, _) = b.convert(rv, Ty::Date, Repr::F64, want, Repr::F64);
        return Ok(b.into_temp(rv, want.clone(), Repr::F64));
    }
    let out = b.temp(want.clone(), Repr::F64);
    let join = b.fresh();
    let null =
        b.rt_call("ts_pg_col_is_null", vec![stmt.clone(), at.clone()], Ty::Bool, Repr::Int);
    let null = b.into_temp(null, Ty::Bool, Repr::Int);
    let absent = b.fresh();
    let present = b.fresh();
    b.terminate(Term::If { cond: null, then: absent, else_: present });
    b.start(absent);
    let (rv, _, _) =
        b.convert(RValue::Use(Operand::Const(Const::Null)), Ty::Null, Repr::F64, want, Repr::F64);
    b.emit(StmtKind::Assign(Place::Local(out), rv));
    b.terminate(Term::Goto(join));
    b.start(present);
    let rv = build(b, at);
    let (rv, _, _) = b.convert(rv, Ty::Date, Repr::F64, want, Repr::F64);
    b.emit(StmtKind::Assign(Place::Local(out), rv));
    b.terminate(Term::Goto(join));
    b.start(join);
    Ok(Operand::Copy(Place::Local(out)))
}

/// Which of the four readers a column takes, where the binder narrowed it.
///
/// From the field's own type, with no side table and no interning key, because
/// for postgres the type settles it: `ts_pg_col_num` switches on what postgres
/// declared and reads an `int4` and a `float8` correctly either way. sqlite
/// needed the reader folded into the layout's key for exactly the case this
/// does not have, a `STRICT INTEGER` and a `STRICT REAL` both being `number`
/// and wanting different calls.
///
/// `None` is the five-member cell, which is what a column this could not
/// narrow keeps.
fn reader_of(want: &Ty) -> Option<(&'static str, Ty)> {
    match want.inner() {
        Ty::Num => Some(("ts_pg_col_num", Ty::Num)),
        Ty::Bool => Some(("ts_pg_col_bool", Ty::Bool)),
        Ty::Str => Some(("ts_pg_col_text", Ty::Str)),
        Ty::TypedArray(crate::ty::Prim::U8) => {
            Some(("ts_pg_col_bytes", Ty::TypedArray(crate::ty::Prim::U8)))
        }
        _ => None,
    }
}

/// The tag `ts_pg_col_kind` answers for a narrowed column, which is what the
/// pin holds postgres to. Zero asks nothing.
fn kind_tag(want: &Ty) -> i64 {
    match want.inner() {
        Ty::Num => 1,
        Ty::Bool => 2,
        Ty::TypedArray(crate::ty::Prim::U8) => 3,
        Ty::Str => 4,
        // The one tag that does more than hold a prediction: it tells the
        // runtime to ask postgres for this column in binary, because a
        // timestamp's text is whatever `DateStyle` says.
        Ty::Date => 5,
        _ => 0,
    }
}

/// What the compiler predicted about a statement, held against what postgres
/// described.
///
/// Both halves of it. The names, because every read after this is positional
/// and a column list read wrongly would answer one column's value under
/// another's name; and the types, because a narrowed read is a load at a width
/// this compiler chose out of a `CREATE TABLE` in the program's own source,
/// which is a claim about a database the program did not make. `runtime/pg.c`
/// does it once per statement however many times this is reached.
fn pin_columns<'a>(b: &mut Builder<'a>, stmt: &Operand, row: &Ty) -> R<()> {
    let Ty::Shape(shape) = row.inner() else { return Ok(()) };
    let Some(sh) = b.a.shapes.get(*shape as usize).cloned() else { return Ok(()) };
    if sh.keys.is_empty() {
        return Ok(());
    }
    let mut names = Vec::with_capacity(sh.keys.len());
    let mut kinds = Vec::with_capacity(sh.keys.len());
    for name in &sh.keys {
        names.push(Operand::Const(Const::Str(b.intern(name))));
        let tag = sh.fields.iter().find(|f| &f.name == name).map_or(0, |f| kind_tag(&f.ty));
        kinds.push(Operand::Const(Const::F64((tag as f64).to_bits())));
    }
    let names = b.into_temp(
        RValue::Array { elem: Ty::Str, elem_repr: Repr::F64, items: names, on_stack: false },
        Ty::Array(Arc::new(Ty::Str)),
        Repr::F64,
    );
    let kinds = b.into_temp(
        RValue::Array { elem: Ty::Num, elem_repr: Repr::F64, items: kinds, on_stack: false },
        Ty::Array(Arc::new(Ty::Num)),
        Repr::F64,
    );
    let pin = b.rt_call("ts_pg_pin_columns", vec![stmt.clone(), names, kinds], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(pin));
    Ok(())
}

/// The union a column of an unreadable statement holds, by the kind postgres
/// declared. Four arms and a `null` that the caller has already tested for.
fn read_cell<'a>(
    b: &mut Builder<'a>,
    stmt: &Operand,
    at: Operand,
    cell: &Ty,
    out: crate::mir::LocalId,
    join: crate::mir::BlockId,
) -> R<Operand> {
    let kind = b.rt_call("ts_pg_col_kind", vec![stmt.clone(), at.clone()], Ty::Num, Repr::Int);
    let kind = b.into_temp(kind, Ty::Num, Repr::Int);
    let arms: [(i64, &str, Ty); 3] = [
        (1, "ts_pg_col_num", Ty::Num),
        (2, "ts_pg_col_bool", Ty::Bool),
        (3, "ts_pg_col_bytes", Ty::TypedArray(crate::ty::Prim::U8)),
    ];
    for (tag, helper, ty) in arms {
        let hit = b.fresh();
        let miss = b.fresh();
        let cond = b.into_temp(
            RValue::Binary(BinOp::Eq, kind.clone(), Operand::Const(Const::Int(tag))),
            Ty::Bool,
            Repr::Int,
        );
        b.terminate(Term::If { cond, then: hit, else_: miss });
        b.start(hit);
        let repr = if ty == Ty::Bool { Repr::Int } else { Repr::F64 };
        let rv = b.rt_call(helper, vec![stmt.clone(), at.clone()], ty.clone(), repr);
        let (rv, _, _) = b.convert(rv, ty, repr, cell, Repr::F64);
        b.emit(StmtKind::Assign(Place::Local(out), rv));
        b.terminate(Term::Goto(join));
        b.start(miss);
    }
    let rv = b.rt_call("ts_pg_col_text", vec![stmt.clone(), at], Ty::Str, Repr::F64);
    let (rv, _, _) = b.convert(rv, Ty::Str, Repr::F64, cell, Repr::F64);
    b.emit(StmtKind::Assign(Place::Local(out), rv));
    b.terminate(Term::Goto(join));
    b.start(join);
    Ok(Operand::Copy(Place::Local(out)))
}

/// The whole row, once stepped.
fn read_row<'a>(
    b: &mut Builder<'a>,
    what: &str,
    span: Span,
    stmt: &Operand,
    row: &Ty,
) -> R<Operand> {
    let row_ty = row.clone();
    match row.inner() {
        Ty::Shape(shape) => {
            let Some(sh) = b.a.shapes.get(*shape as usize).cloned() else {
                return err(b.file, span, "a row has no layout");
            };
            let (names, fields) = (sh.keys, sh.fields);
            // The layout is alphabetical and the statement answers in the
            // order the columns were written, so the field read at position
            // `i` is stored in the slot the sorted name list gives it.
            let mut slots: Vec<Option<Operand>> = vec![None; fields.len()];
            for (col, name) in names.iter().enumerate() {
                let at = Operand::Const(Const::F64((col as f64).to_bits()));
                let Some(slot) = fields.iter().position(|f| &f.name == name) else {
                    return err(b.file, span, "a result column has no field in its row");
                };
                let want = fields[slot].ty.clone();
                slots[slot] = Some(read_field(b, stmt, at, &want)?);
            }
            let mut items = Vec::with_capacity(slots.len());
            for s in slots {
                match s {
                    Some(o) => items.push(o),
                    None => return err(b.file, span, "a row field has no result column"),
                }
            }
            let present = crate::mir::Presence::all();
            Ok(b.into_temp(
                RValue::Object { shape: *shape, fields: items, present, spread: Vec::new(), on_stack: false },
                row.clone(),
                Repr::F64,
            ))
        }
        // The hash table, for a statement whose column list this could not
        // read. Written second and on purpose: the laid-out row is the claim
        // and this is the fallback, and it is what every other client does for
        // every statement there is.
        Ty::Dict(cell) => {
            let cell = (**cell).clone();
            let row = b.rt_call(
                "ts_sqlite_row_new",
                vec![elem_ops_operand(&cell)],
                row.clone(),
                Repr::F64,
            );
            let row = b.into_temp(row, row_ty, Repr::F64);
            let n = b.rt_call("ts_pg_column_count", vec![stmt.clone()], Ty::Num, Repr::F64);
            let n = b.into_temp(n, Ty::Num, Repr::F64);
            let i = b.temp(Ty::Num, Repr::F64);
            b.emit(StmtKind::Assign(
                Place::Local(i),
                RValue::Use(Operand::Const(Const::F64(0f64.to_bits()))),
            ));
            let head = b.fresh();
            let body = b.fresh();
            let done = b.fresh();
            b.terminate(Term::Goto(head));

            b.start(head);
            let more = b.into_temp(
                RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(i)), n),
                Ty::Bool,
                Repr::Int,
            );
            b.terminate(Term::If { cond: more, then: body, else_: done });

            b.start(body);
            let at = Operand::Copy(Place::Local(i));
            let name =
                b.rt_call("ts_pg_column_name", vec![stmt.clone(), at.clone()], Ty::Str, Repr::F64);
            let name = b.into_temp(name, Ty::Str, Repr::F64);
            let value = read_field(b, stmt, at, &cell)?;
            b.dict_set(row.clone(), name, value);
            let next = b.into_temp(
                RValue::Binary(
                    BinOp::Add,
                    Operand::Copy(Place::Local(i)),
                    Operand::Const(Const::F64(1f64.to_bits())),
                ),
                Ty::Num,
                Repr::F64,
            );
            b.emit(StmtKind::Assign(Place::Local(i), RValue::Use(next)));
            b.terminate(Term::Goto(head));

            b.start(done);
            Ok(row)
        }
        other => err(
            b.file,
            span,
            format!("`{what}` answers a row, and this statement answers a {other}"),
        ),
    }
}

/// `stmt.runMany(rows)`: the same statement over every row, pipelined.
///
/// This is the only large number left in a postgres client and it is a
/// protocol feature rather than a client one: the `Bind` and `Execute` for
/// every row go out back to back and the answers are read after. Measured, a
/// hundred thousand inserts inside one transaction are 13.10 microseconds a
/// row one round trip at a time and 1.91 pipelined, against 6.65 for bun's
/// fastest ergonomic form and 18.88 for the way a loop is usually written.
///
/// **The rows are an array of tuples and nothing else.** A `(string |
/// number)[][]` does not say which parameter is which type, so binding one
/// would be a tag test per parameter per row, which is the dispatch this whole
/// boundary exists to remove. A tuple says it, so the binds are the same
/// straight line `run` emits and the refusal names what was written instead.
pub fn run_many<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let (stmt, _) = stmt_of(b, &cx)?;
    if cx.call.arguments.len() != 1 {
        return err(b.file, cx.span, "`runMany` takes one array of rows");
    }
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`runMany` needs the rows to run");
    };
    let (rv, ty, repr) = b.expr(e)?;
    let Ty::Array(elem) = ty.inner().clone() else {
        return err(
            b.file,
            cx.span,
            format!("`runMany` takes an array of rows, and this is a {}", ty),
        );
    };
    let Ty::Tuple(parts) = elem.inner().clone() else {
        return err(
            b.file,
            cx.span,
            format!(
                "`runMany` takes an array of tuples, one per row, so that every \
                 parameter's type is known where it is bound; this is an array of \
                 {}. `[[1, \"a\"], [2, \"b\"]]` written out is one, and so is an \
                 `Array<[number, string]>` annotation on the variable holding them",
                b.a.show(elem.inner())
            ),
        );
    };
    let Some(&tshape) = b.a.tuple_shape.get(parts.as_slice()) else {
        return err(b.file, cx.span, "this tuple type has no layout");
    };
    let rows = b.materialise(rv, ty, repr);
    let Some(base) = rows.local() else {
        return err(b.file, cx.span, "`runMany` needs the rows in a local");
    };

    // A pipeline is one conversation however many `Sync`es it takes, so the
    // borrow is taken here and given back at `ts_pg_pipeline_end`.
    wait_for_conn(b, "ts_pg_stmt_ready", "ts_pg_stmt_wait", &stmt, cx.span)?;
    let start = b.rt_call("ts_pg_pipeline_begin", vec![stmt.clone()], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(start));
    let len = b.into_temp(RValue::Len(rows), Ty::Num, Repr::Int);
    let i = b.temp(Ty::Num, Repr::Int);
    b.emit(StmtKind::Assign(Place::Local(i), RValue::Use(Operand::Const(Const::Int(0)))));

    let head = b.fresh();
    let body = b.fresh();
    let done = b.fresh();
    b.terminate(Term::Goto(head));

    b.start(head);
    let more = b.into_temp(
        RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(i)), len),
        Ty::Bool,
        Repr::Int,
    );
    b.terminate(Term::If { cond: more, then: body, else_: done });

    b.start(body);
    let row = b.into_temp(
        RValue::Load(Place::Index {
            base,
            index: Box::new(Operand::Copy(Place::Local(i))),
        }),
        elem.inner().clone(),
        Repr::F64,
    );
    let Some(rowl) = row.local() else {
        return err(b.file, cx.span, "`runMany` needs a row in a local");
    };
    let reset = b.rt_call("ts_pg_bind_reset", vec![stmt.clone()], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(reset));
    for (k, part) in parts.iter().enumerate() {
        let load = RValue::Load(Place::Field {
            base: rowl,
            index: k as u32,
            owner: FieldOwner::Tuple(tshape),
        });
        bind_value(b, "`runMany`", cx.span, &stmt, load, part.clone(), Repr::F64)?;
    }
    let queue = b.rt_call("ts_pg_queue", vec![stmt.clone()], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(queue));
    let next = b.into_temp(
        RValue::Binary(
            BinOp::Add,
            Operand::Copy(Place::Local(i)),
            Operand::Const(Const::Int(1)),
        ),
        Ty::Num,
        Repr::Int,
    );
    b.emit(StmtKind::Assign(Place::Local(i), RValue::Use(next)));
    b.terminate(Term::Goto(head));

    b.start(done);
    let changes = b.rt_call("ts_pg_pipeline_end", vec![stmt], Ty::Num, Repr::F64);
    let changes = b.into_temp(changes, Ty::Num, Repr::F64);
    let out = cx.ty.clone();
    let Ty::Shape(shape) = out.inner() else {
        return err(b.file, cx.span, "`runMany` answers a record");
    };
    Ok((
        RValue::Object { shape: *shape, fields: vec![changes], present: crate::mir::Presence::all(), spread: Vec::new(), on_stack: false },
        out,
        Repr::F64,
    ))
}

pub fn run<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let (stmt, _) = stmt_of(b, &cx)?;
    bind_all(b, &cx, &stmt)?;
    // The walk to its end, which is what leaves the connection ready for the
    // statement after this one. A command that answers no rows still has a
    // `CommandComplete` and a `ReadyForQuery` to read.
    let head = b.fresh();
    let again = b.fresh();
    let done = b.fresh();
    b.terminate(Term::Goto(head));
    b.start(head);
    let cond = b.rt_call("ts_pg_step", vec![stmt.clone()], Ty::Bool, Repr::Int);
    let cond = b.into_temp(cond, Ty::Bool, Repr::Int);
    b.terminate(Term::If { cond, then: again, else_: done });
    b.start(again);
    b.terminate(Term::Goto(head));
    b.start(done);

    let changes = b.rt_call("ts_pg_affected", vec![stmt], Ty::Num, Repr::F64);
    let changes = b.into_temp(changes, Ty::Num, Repr::F64);
    let ty = cx.ty.clone();
    let Ty::Shape(shape) = ty.inner() else {
        return err(b.file, cx.span, "`run` answers a record");
    };
    Ok((
        RValue::Object { shape: *shape, fields: vec![changes], present: crate::mir::Presence::all(), spread: Vec::new(), on_stack: false },
        ty,
        Repr::F64,
    ))
}

pub fn get<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let (stmt, row) = stmt_of(b, &cx)?;
    let ty = cx.ty.clone();
    let out = b.temp(ty.clone(), Repr::F64);
    bind_all(b, &cx, &stmt)?;
    let cond = b.rt_call("ts_pg_step", vec![stmt.clone()], Ty::Bool, Repr::Int);
    let cond = b.into_temp(cond, Ty::Bool, Repr::Int);
    let have = b.fresh();
    let none = b.fresh();
    let join = b.fresh();
    b.terminate(Term::If { cond, then: have, else_: none });

    b.start(have);
    let value = read_row(b, cx.name(), cx.span, &stmt, &row)?;
    let (rv, _, _) = b.convert(RValue::Use(value), row.clone(), Repr::F64, &ty, Repr::F64);
    b.emit(StmtKind::Assign(Place::Local(out), rv));
    // The rest of the walk, so the connection is ready for the next statement.
    let drain = b.fresh();
    let drained = b.fresh();
    b.terminate(Term::Goto(drain));
    b.start(drain);
    let more = b.rt_call("ts_pg_step", vec![stmt.clone()], Ty::Bool, Repr::Int);
    let more = b.into_temp(more, Ty::Bool, Repr::Int);
    b.terminate(Term::If { cond: more, then: drain, else_: drained });
    b.start(drained);
    b.terminate(Term::Goto(join));

    b.start(none);
    b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Undef))));
    b.terminate(Term::Goto(join));

    b.start(join);
    Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty, Repr::F64))
}

/// `stmt.values()`: each row as a tuple, read positionally.
///
/// Simpler than `all` rather than harder, and the reason is worth a line. A
/// record's fields are stored alphabetically so that two object literals
/// written in different orders share one layout, so `read_row` has to map
/// column *i* to the slot the sorted name list gives it. A tuple is positional
/// by construction, so column *i* is position *i* and there is no map at all.
pub fn values<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let (stmt, _) = stmt_of(b, &cx)?;
    let ty = cx.ty.clone();
    let Ty::Array(elem) = ty.inner().clone() else {
        return err(b.file, cx.span, "`values` answers rows");
    };
    let Ty::Tuple(parts) = elem.inner().clone() else {
        return err(b.file, cx.span, "`values` answers a tuple per row");
    };
    let Some(&tshape) = b.a.tuple_shape.get(parts.as_slice()) else {
        return err(b.file, cx.span, "this tuple type has no layout");
    };
    let rows = b.into_temp(
        RValue::Array { elem: (*elem).clone(), elem_repr: Repr::F64, items: Vec::new(), on_stack: false },
        ty.clone(),
        Repr::F64,
    );
    bind_all(b, &cx, &stmt)?;

    let head = b.fresh();
    let body = b.fresh();
    let done = b.fresh();
    b.terminate(Term::Goto(head));

    b.start(head);
    let cond = b.rt_call("ts_pg_step", vec![stmt.clone()], Ty::Bool, Repr::Int);
    let cond = b.into_temp(cond, Ty::Bool, Repr::Int);
    b.terminate(Term::If { cond, then: body, else_: done });

    b.start(body);
    let mut items = Vec::with_capacity(parts.len());
    for (i, want) in parts.iter().enumerate() {
        let at = Operand::Const(Const::F64((i as f64).to_bits()));
        items.push(read_field(b, &stmt, at, want)?);
    }
    let value = b.into_temp(
        RValue::tuple(tshape, items),
        (*elem).clone(),
        Repr::F64,
    );
    let slot = b.slot_temp((*elem).clone(), Repr::F64, &rows);
    let call = b.rt_call("ts_array_push_slot", vec![rows.clone()], (*elem).clone(), Repr::F64);
    b.emit(StmtKind::Assign(Place::Local(slot), call));
    b.emit(StmtKind::Assign(Place::Cell(slot), RValue::Use(value)));
    b.terminate(Term::Goto(head));

    b.start(done);
    Ok((RValue::Use(rows), ty, Repr::F64))
}

pub fn all<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let (stmt, row) = stmt_of(b, &cx)?;
    let ty = cx.ty.clone();
    let rows = b.into_temp(
        RValue::Array { elem: row.clone(), elem_repr: Repr::F64, items: Vec::new(), on_stack: false },
        ty.clone(),
        Repr::F64,
    );
    bind_all(b, &cx, &stmt)?;

    let head = b.fresh();
    let body = b.fresh();
    let done = b.fresh();
    b.terminate(Term::Goto(head));

    b.start(head);
    let cond = b.rt_call("ts_pg_step", vec![stmt.clone()], Ty::Bool, Repr::Int);
    let cond = b.into_temp(cond, Ty::Bool, Repr::Int);
    b.terminate(Term::If { cond, then: body, else_: done });

    b.start(body);
    let value = read_row(b, cx.name(), cx.span, &stmt, &row)?;
    let slot = b.slot_temp(row.clone(), Repr::F64, &rows);
    let call = b.rt_call("ts_array_push_slot", vec![rows.clone()], row.clone(), Repr::F64);
    b.emit(StmtKind::Assign(Place::Local(slot), call));
    b.emit(StmtKind::Assign(Place::Cell(slot), RValue::Use(value)));
    b.terminate(Term::Goto(head));

    b.start(done);
    Ok((RValue::Use(rows), ty, Repr::F64))
}
