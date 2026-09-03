//! `node:sqlite`, whose two interesting members are the binds and the row.
//!
//! Both are the same argument and it is this project's own. The types of what
//! a program binds are known where it binds them, so `stmt.run(i, name, v)` is
//! three `sqlite3_bind_*` calls and nothing between them, where node reaches a
//! marshaller that asks each value what it is. The column list of a `SELECT`
//! written out in the source is known too, so a row is a record the compiler
//! laid out and the reads are stores at fixed offsets, where node walks
//! `sqlite3_column_name` and hashes a key per cell.
//!
//! What a cell holds is the one thing sqlite decides at run time, so that stays
//! a switch: `sqlite3_column_type` and then the one reader its answer names.
//! Five arms, emitted, and the value goes into the union under the tag the
//! compiler chose rather than into a box that carries its own type for ever.

use super::super::*;
use super::Cx;

/// `sqlite3_column_type`'s answers, which `runtime/sqlite.c` passes straight
/// through.
const INTEGER: i64 = 1;
const FLOAT: i64 = 2;
const TEXT: i64 = 3;
const BLOB: i64 = 4;

/// The statement a member was called on, and the row it answers.
fn stmt_of<'a>(b: &Builder<'a>, cx: &Cx<'a>) -> R<(Operand, Ty)> {
    let recv = cx.receiver(b)?;
    let Ty::Statement(row) = cx.recv_ty.inner() else {
        return err(
            b.file,
            cx.span,
            format!("`{}` is a statement's, and this is a {}", cx.name(), cx.recv_ty),
        );
    };
    Ok((recv, (**row).clone()))
}

/// `db.prepare(sql)`.
///
/// The call is one runtime call and then, where the column list was readable,
/// one more that holds the prediction against sqlite's own. That second one is
/// what makes every column read after it positional: it is paid once per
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
    let rv = b.rt_call("ts_sqlite_prepare", vec![recv, sql], ty.clone(), Repr::F64);

    let Ty::Statement(row) = ty.inner() else { return Ok((rv, ty, Repr::F64)) };
    let Ty::Shape(shape) = row.inner() else { return Ok((rv, ty, Repr::F64)) };
    let names = written_columns(b, *shape);
    if names.is_empty() {
        return Ok((rv, ty, Repr::F64));
    }
    let stmt = b.into_temp(rv, ty.clone(), Repr::F64);
    let items: Vec<Operand> =
        names.iter().map(|n| Operand::Const(Const::Str(b.intern(n)))).collect();
    let list = b.into_temp(
        RValue::Array { elem: Ty::Str, elem_repr: Repr::F64, items },
        Ty::Array(Box::new(Ty::Str)),
        Repr::F64,
    );
    let pin =
        b.rt_call("ts_sqlite_pin_columns", vec![stmt.clone(), list], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(pin));
    Ok((RValue::Use(stmt), ty, Repr::F64))
}

/// The result columns in the order the statement answers them, which is the
/// order they were written and not the alphabetical one the layout uses.
fn written_columns(b: &Builder<'_>, shape: u32) -> Vec<String> {
    b.a.shapes.get(shape as usize).map(|s| s.keys.clone()).unwrap_or_default()
}

/// One bind, from the type the compiler already has.
///
/// This is the whole argument in four lines: an argument's type is known here,
/// so which `sqlite3_bind_*` it is, is settled while compiling and the call is
/// the one instruction the C would have written.
fn bind<'a>(
    b: &mut Builder<'a>,
    cx: &Cx<'a>,
    stmt: &Operand,
    at: usize,
    e: &'a Expression<'a>,
) -> R<()> {
    let index = Operand::Const(Const::F64(((at + 1) as f64).to_bits()));
    let (rv, ty, repr) = b.expr(e)?;
    let inner = ty.inner().clone();
    if matches!(inner, Ty::Null | Ty::Undef) {
        let rv =
            b.rt_call("ts_sqlite_bind_null", vec![stmt.clone(), index], Ty::Void, Repr::Int);
        b.emit(StmtKind::Eval(rv));
        return Ok(());
    }
    let o = b.materialise(rv, ty, repr);
    let (helper, value) = match &inner {
        // An integer representation binds as one. `sqlite3_bind_int64` of a
        // value the compiler is already holding in an `i64` is exact where
        // going through a double would not be.
        Ty::Num | Ty::NumSet(_) => {
            let helper =
                if repr == Repr::Int { "ts_sqlite_bind_int" } else { "ts_sqlite_bind_double" };
            (helper, b.coerce(o, inner.clone(), repr, Repr::F64))
        }
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => ("ts_sqlite_bind_text", o),
        Ty::BigInt => ("ts_sqlite_bind_bigint", o),
        Ty::TypedArray(_) => ("ts_sqlite_bind_blob", o),
        other => {
            return err(
                b.file,
                cx.span,
                format!(
                    "`{}` binds a null, a number, a bigint, a string or bytes, and \
                     this argument is a {other}",
                    cx.name()
                ),
            )
        }
    };
    let rv = b.rt_call(helper, vec![stmt.clone(), index, value], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(rv));
    Ok(())
}

/// Every argument written at the call, bound in order.
///
/// Node also takes an object of named parameters in the first position. That
/// is a `Todo` rather than a guess: the keys would have to be resolved through
/// `sqlite3_bind_parameter_index` and the prefix rules
/// `setAllowBareNamedParameters` decides, and none of it is settled here yet.
/// What a call does before it binds: the reset a previous walk may still owe,
/// and the clear only where this call writes fewer parameters than the text
/// has. How many it writes is known here, which is what lets the runtime skip
/// both in the ordinary case.
fn begin<'a>(b: &mut Builder<'a>, cx: &Cx<'a>, stmt: &Operand) {
    let n = cx.visible.unwrap_or(cx.call.arguments.len());
    let rv = b.rt_call(
        "ts_sqlite_begin",
        vec![stmt.clone(), Operand::Const(Const::F64((n as f64).to_bits()))],
        Ty::Void,
        Repr::Int,
    );
    b.emit(StmtKind::Eval(rv));
}

fn bind_all<'a>(b: &mut Builder<'a>, cx: &Cx<'a>, stmt: &Operand) -> R<()> {
    let n = cx.visible.unwrap_or(cx.call.arguments.len());
    for at in 0..n {
        let Some(e) = cx.call.arguments.get(at).and_then(|a| a.as_expression()) else {
            return err(b.file, cx.span, format!("`{}` takes values, not a spread", cx.name()));
        };
        if let Expression::ObjectExpression(_) = e.without_parentheses() {
            return err(
                b.file,
                cx.span,
                format!(
                    "`{}` does not bind named parameters yet; pass them by position",
                    cx.name()
                ),
            );
        }
        bind(b, cx, stmt, at, e)?;
    }
    Ok(())
}

/// Whether this statement was told to read integers as BigInts, read once per
/// call rather than per cell.
///
/// It has to be a run-time question. `setReadBigInts` is a call the program
/// makes after the type is settled, so the union names both `number` and
/// `bigint` and this is what picks between them; hoisting it out of the walk is
/// what keeps the cost to one predicted branch.
fn bigint_flag<'a>(b: &mut Builder<'a>, stmt: &Operand) -> Operand {
    let rv = b.rt_call("ts_sqlite_reads_bigints", vec![stmt.clone()], Ty::Bool, Repr::Int);
    b.into_temp(rv, Ty::Bool, Repr::Int)
}

/// One cell, as the union a column holds.
///
/// `sqlite3_column_type` and then the reader its answer names, both emitted.
/// The five arms each widen into the union through the ordinary conversion, so
/// the tag is the one `ty::sum_slots` chose and a program narrowing the value
/// with `typeof` reads it back the way it reads back every other union here.
fn read_cell<'a>(
    b: &mut Builder<'a>,
    stmt: &Operand,
    col: usize,
    cell: &Ty,
    bigints: &Operand,
) -> R<Operand> {
    let out = b.temp(cell.clone(), Repr::F64);
    let at = Operand::Const(Const::F64((col as f64).to_bits()));
    let kind = b.rt_call(
        "ts_sqlite_col_type",
        vec![stmt.clone(), at.clone()],
        Ty::Num,
        Repr::Int,
    );
    let kind_at = b.temp(Ty::Num, Repr::Int);
    b.emit(StmtKind::Assign(Place::Local(kind_at), kind));

    let join = b.fresh();
    // An arm per storage class, each testing the tag and falling through to
    // the next. The order is the one a row is actually made of: an integer,
    // then text, then a float, then a blob, and `NULL` is what is left.
    // `INTEGER` is the one that asks a second question, which `bigint_flag`
    // above is.
    let arms: [(i64, &str, Ty); 4] = [
        (INTEGER, "ts_sqlite_col_int", Ty::Num),
        (TEXT, "ts_sqlite_col_text", Ty::Str),
        (FLOAT, "ts_sqlite_col_double", Ty::Num),
        (BLOB, "ts_sqlite_col_blob", Ty::TypedArray(crate::ty::Prim::U8)),
    ];

    for (tag, helper, ty) in arms {
        let hit = b.fresh();
        let miss = b.fresh();
        let cond = b.into_temp(
            RValue::Binary(
                BinOp::Eq,
                Operand::Copy(Place::Local(kind_at)),
                Operand::Const(Const::Int(tag)),
            ),
            Ty::Bool,
            Repr::Int,
        );
        b.terminate(Term::If { cond, then: hit, else_: miss });
        b.start(hit);
        if tag == INTEGER {
            let wide = b.fresh();
            let plain = b.fresh();
            b.terminate(Term::If { cond: bigints.clone(), then: wide, else_: plain });
            b.start(wide);
            let rv = b.rt_call(
                "ts_sqlite_col_bigint",
                vec![stmt.clone(), at.clone()],
                Ty::BigInt,
                Repr::F64,
            );
            let (rv, _, _) = b.convert(rv, Ty::BigInt, Repr::F64, cell, Repr::F64);
            b.emit(StmtKind::Assign(Place::Local(out), rv));
            b.terminate(Term::Goto(join));
            b.start(plain);
        }
        let rv = b.rt_call(helper, vec![stmt.clone(), at.clone()], ty.clone(), Repr::F64);
        let (rv, _, _) = b.convert(rv, ty, Repr::F64, cell, Repr::F64);
        b.emit(StmtKind::Assign(Place::Local(out), rv));
        b.terminate(Term::Goto(join));
        b.start(miss);
    }
    // `SQLITE_NULL`, which node answers as `null` and not as `undefined`.
    let (rv, _, _) =
        b.convert(RValue::Use(Operand::Const(Const::Null)), Ty::Null, Repr::F64, cell, Repr::F64);
    b.emit(StmtKind::Assign(Place::Local(out), rv));
    b.terminate(Term::Goto(join));

    b.start(join);
    Ok(Operand::Copy(Place::Local(out)))
}

/// The whole row, once stepped.
///
/// For a laid-out row this is `n` cell reads and one `Object`, which is one
/// allocation and `n` stores at offsets the compiler chose. For node's record
/// it is the same reads into a hash table, which is what a statement whose
/// text could not be read pays and what node pays for every statement.
fn read_row<'a>(
    b: &mut Builder<'a>,
    cx: &Cx<'a>,
    stmt: &Operand,
    row: &Ty,
    bigints: &Operand,
) -> R<Operand> {
    match row.inner() {
        Ty::Shape(shape) => {
            let Some(sh) = b.a.shapes.get(*shape as usize).cloned() else {
                return err(b.file, cx.span, "a row has no layout");
            };
            let (names, fields) = (sh.keys, sh.fields);
            let cell = fields.first().map_or(Ty::Unknown, |f| f.ty.clone());
            // The layout is alphabetical and the statement answers in the
            // order the columns were written, so the cell read at position `i`
            // is stored in the slot the sorted name list gives it. Getting
            // this backwards is silent memory corruption rather than a build
            // failure, which is why `api::record` says the same thing twice.
            let mut slots: Vec<Option<Operand>> = vec![None; fields.len()];
            for (col, name) in names.iter().enumerate() {
                let value = read_cell(b, stmt, col, &cell, bigints)?;
                let Some(slot) = fields.iter().position(|f| &f.name == name) else {
                    return err(b.file, cx.span, "a result column has no field in its row");
                };
                slots[slot] = Some(value);
            }
            let mut items = Vec::with_capacity(slots.len());
            for s in slots {
                match s {
                    Some(o) => items.push(o),
                    None => return err(b.file, cx.span, "a row field has no result column"),
                }
            }
            let present = if fields.len() >= 32 { u32::MAX } else { (1u32 << fields.len()) - 1 };
            Ok(b.into_temp(
                RValue::Object { shape: *shape, fields: items, present, spread: Vec::new() },
                row.clone(),
                Repr::F64,
            ))
        }
        // Node's own record, for a statement whose column list this could not
        // read. Declared and not built: what it needs is the hash insert per
        // cell that the laid-out row exists to avoid, and building the slow
        // half before the fast one is measured would settle nothing.
        Ty::Dict(_) => err(
            b.file,
            cx.span,
            format!(
                "`{}` needs the statement's column list, and this one's text \
                 could not be read: write the columns out rather than `*`, in a \
                 string literal, and it takes the laid-out row",
                cx.name()
            ),
        ),
        other => err(
            b.file,
            cx.span,
            format!("a statement answers a row, and this one answers a {other}"),
        ),
    }
}

pub fn run<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let (stmt, _) = stmt_of(b, &cx)?;
    begin(b, &cx, &stmt);
    bind_all(b, &cx, &stmt)?;
    let stepped = b.rt_call("ts_sqlite_step", vec![stmt.clone()], Ty::Bool, Repr::Int);
    b.emit(StmtKind::Eval(stepped));
    let changes =
        b.rt_call("ts_sqlite_changes", vec![stmt.clone()], Ty::Num, Repr::F64);
    let changes = b.into_temp(changes, Ty::Num, Repr::F64);
    let rowid =
        b.rt_call("ts_sqlite_last_rowid", vec![stmt.clone()], Ty::Num, Repr::F64);
    let rowid = b.into_temp(rowid, Ty::Num, Repr::F64);
    let reset = b.rt_call("ts_sqlite_reset_keep", vec![stmt], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(reset));
    let ty = cx.ty.clone();
    let Ty::Shape(shape) = ty.inner() else {
        return err(b.file, cx.span, "`run` answers a record");
    };
    // The layout is alphabetical, `changes` before `lastInsertRowid`, which is
    // also the order node enumerates them in, so the two happen to agree.
    // `api::sqlite::changes_ty` is where the field list is written.
    Ok((
        RValue::Object {
            shape: *shape,
            fields: vec![changes, rowid],
            present: 0b11,
            spread: Vec::new(),
        },
        ty,
        Repr::F64,
    ))
}

pub fn get<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let (stmt, row) = stmt_of(b, &cx)?;
    let bigints = bigint_flag(b, &stmt);
    let ty = cx.ty.clone();
    let out = b.temp(ty.clone(), Repr::F64);
    begin(b, &cx, &stmt);
    bind_all(b, &cx, &stmt)?;
    let cond = b.rt_call("ts_sqlite_step", vec![stmt.clone()], Ty::Bool, Repr::Int);
    let cond = b.into_temp(cond, Ty::Bool, Repr::Int);
    let have = b.fresh();
    let none = b.fresh();
    let join = b.fresh();
    b.terminate(Term::If { cond, then: have, else_: none });

    b.start(have);
    let value = read_row(b, &cx, &stmt, &row, &bigints)?;
    let (rv, _, _) = b.convert(RValue::Use(value), row.clone(), Repr::F64, &ty, Repr::F64);
    b.emit(StmtKind::Assign(Place::Local(out), rv));
    let reset = b.rt_call("ts_sqlite_reset_keep", vec![stmt.clone()], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(reset));
    b.terminate(Term::Goto(join));

    b.start(none);
    b.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Undef))));
    b.terminate(Term::Goto(join));

    b.start(join);
    Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty, Repr::F64))
}

pub fn all<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let (stmt, row) = stmt_of(b, &cx)?;
    let bigints = bigint_flag(b, &stmt);
    let ty = cx.ty.clone();
    let rows = b.into_temp(
        RValue::Array { elem: row.clone(), elem_repr: Repr::F64, items: Vec::new() },
        ty.clone(),
        Repr::F64,
    );
    begin(b, &cx, &stmt);
    bind_all(b, &cx, &stmt)?;

    let head = b.fresh();
    let body = b.fresh();
    let done = b.fresh();
    b.terminate(Term::Goto(head));

    b.start(head);
    let cond = b.rt_call("ts_sqlite_step", vec![stmt.clone()], Ty::Bool, Repr::Int);
    let cond = b.into_temp(cond, Ty::Bool, Repr::Int);
    b.terminate(Term::If { cond, then: body, else_: done });

    b.start(body);
    let value = read_row(b, &cx, &stmt, &row, &bigints)?;
    let slot = b.slot_temp(row.clone(), Repr::F64, &rows);
    let call = b.rt_call("ts_array_push_slot", vec![rows.clone()], row.clone(), Repr::F64);
    b.emit(StmtKind::Assign(Place::Local(slot), call));
    b.emit(StmtKind::Assign(Place::Cell(slot), RValue::Use(value)));
    b.terminate(Term::Goto(head));

    b.start(done);
    let reset = b.rt_call("ts_sqlite_reset_keep", vec![stmt], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(reset));
    Ok((RValue::Use(rows), ty, Repr::F64))
}

pub fn iterate<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let _ = stmt_of(b, &cx)?;
    err(
        b.file,
        cx.span,
        "`iterate` is declared and not built yet; `all` answers the same rows",
    )
}
