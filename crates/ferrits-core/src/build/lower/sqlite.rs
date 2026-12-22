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

use std::sync::Arc;
use super::super::*;
use super::Cx;
use crate::infer::Cell;

/// `sqlite3_column_type`'s answers, which `runtime/sqlite.c` passes straight
/// through.
const INTEGER: i64 = 1;
const FLOAT: i64 = 2;
const TEXT: i64 = 3;
const BLOB: i64 = 4;
const NULL: i64 = 5;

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
        RValue::Array { elem: Ty::Str, elem_repr: Repr::F64, items, on_stack: false },
        Ty::Array(Arc::new(Ty::Str)),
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
fn bind_operand<'a>(
    b: &mut Builder<'a>,
    cx: &Cx<'a>,
    stmt: &Operand,
    index: Operand,
    o: Operand,
    ty: Ty,
    repr: Repr,
) -> R<()> {
    let inner = ty.inner().clone();
    if matches!(inner, Ty::Null | Ty::Undef) {
        let rv =
            b.rt_call("ts_sqlite_bind_null", vec![stmt.clone(), index], Ty::Void, Repr::Int);
        b.emit(StmtKind::Eval(rv));
        return Ok(());
    }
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
        Ty::Sum(_) => {
            // Convert any subset/variant of SQLInputValue to the canonical 5-way
            // SQLite cell sum (`null | number | bigint | string | Uint8Array`)
            // and dispatch in `ts_sqlite_bind_cell`.
            let want_members = crate::api::sqlite::output_members();
            let cell_sum = b.a.sums.iter().position(|s| {
                s.members.len() == want_members.len()
                    && want_members.iter().all(|m| s.members.contains(m))
            });
            if let Some(id) = cell_sum {
                let cell_ty = Ty::Sum(id as u32);
                let (cv, ct, cr) = b.convert(RValue::Use(o), ty, repr, &cell_ty, Repr::F64);
                let cell = b.materialise(cv, ct, cr);
                ("ts_sqlite_bind_cell", cell)
            } else {
                return err(
                    b.file,
                    cx.span,
                    format!(
                        "`{}` binds a null, a number, a bigint, a string or bytes, and \
                         this argument is a {inner}",
                        cx.name()
                    ),
                );
            }
        }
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

fn bind<'a>(
    b: &mut Builder<'a>,
    cx: &Cx<'a>,
    stmt: &Operand,
    index: Operand,
    e: &'a Expression<'a>,
) -> R<()> {
    let (rv, ty, repr) = b.expr(e)?;
    let inner = ty.inner().clone();
    if matches!(inner, Ty::Null | Ty::Undef) {
        let rv =
            b.rt_call("ts_sqlite_bind_null", vec![stmt.clone(), index], Ty::Void, Repr::Int);
        b.emit(StmtKind::Eval(rv));
        return Ok(());
    }
    let o = b.materialise(rv, ty.clone(), repr);
    bind_operand(b, cx, stmt, index, o, ty, repr)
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
    let has_spread = cx.call.arguments.iter().any(|a| matches!(a, Argument::SpreadElement(_)));
    let n = if has_spread { 0 } else { cx.visible.unwrap_or(cx.call.arguments.len()) };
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
    let mut first = 0;
    // Node takes an object of named parameters in the first position and then
    // whatever is left by position, so the two halves are bound in that order
    // and the second half is numbered over the parameters sqlite gives no name
    // to rather than over 1..n.
    if let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression())
        && let Expression::ObjectExpression(o) = e.without_parentheses()
    {
        first = 1;
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                return err(
                    b.file,
                    cx.span,
                    format!("`{}`'s named parameters take no spread", cx.name()),
                );
            };
            let Some(name) = p.key.static_name() else {
                return err(
                    b.file,
                    cx.span,
                    format!(
                        "a named parameter of `{}` has to be written out; a \
                         computed key is a name this compiler cannot read",
                        cx.name()
                    ),
                );
            };
            let name = b.intern(name.as_ref());
            let rv = b.rt_call(
                "ts_sqlite_bind_index",
                vec![stmt.clone(), Operand::Const(Const::Str(name))],
                Ty::Num,
                Repr::F64,
            );
            let at = b.into_temp(rv, Ty::Num, Repr::F64);
            bind(b, cx, stmt, at, &p.value)?;
        }
    }
    let mut fixed_count = 0usize;
    for at in first..n {
        if let Some(Argument::SpreadElement(sp)) = cx.call.arguments.get(at) {
            let (arv, aty, ar) = b.expr(&sp.argument)?;
            let Ty::Array(elem_ty) = aty.inner().clone() else {
                return err(b.file, cx.span, format!("`{}` spread argument must be an array", cx.name()));
            };
            let arr = b.materialise(arv, aty, ar);
            let Some(arr_base) = arr.local() else {
                return err(b.file, cx.span, format!("`{}` spread array must live in a local", cx.name()));
            };
            let len = b.into_temp(RValue::Len(arr), Ty::Num, Repr::Int);
            let idx = b.temp(Ty::Num, Repr::Int);
            b.emit(StmtKind::Assign(Place::Local(idx), RValue::Use(Operand::Const(Const::Int(0)))));
            let head = b.fresh();
            let body = b.fresh();
            let done = b.fresh();
            b.terminate(Term::Goto(head));
            b.start(head);
            let cond = b.into_temp(
                RValue::Binary(BinOp::Lt, Operand::Copy(Place::Local(idx)), len),
                Ty::Bool,
                Repr::Int,
            );
            b.terminate(Term::If { cond, then: body, else_: done });
            b.start(body);
            let elem_repr = b.a.elem_repr(&elem_ty);
            let elem = b.into_temp(
                RValue::Load(Place::Index {
                    base: arr_base,
                    index: Box::new(Operand::Copy(Place::Local(idx))),
                }),
                (*elem_ty).clone(),
                elem_repr,
            );
            let one_based_i = b.into_temp(
                RValue::Binary(
                    BinOp::Add,
                    Operand::Copy(Place::Local(idx)),
                    Operand::Const(Const::Int((fixed_count + 1) as i64)),
                ),
                Ty::Num,
                Repr::Int,
            );
            let one_based = b.into_temp(
                RValue::Cast { op: CastOp::IntToF64, val: one_based_i },
                Ty::Num,
                Repr::F64,
            );
            let param_idx = if first == 0 {
                one_based
            } else {
                let zero_based_i = b.into_temp(
                    RValue::Binary(
                        BinOp::Add,
                        Operand::Copy(Place::Local(idx)),
                        Operand::Const(Const::Int(fixed_count as i64)),
                    ),
                    Ty::Num,
                    Repr::Int,
                );
                let zero_based = b.into_temp(
                    RValue::Cast { op: CastOp::IntToF64, val: zero_based_i },
                    Ty::Num,
                    Repr::F64,
                );
                let rv = b.rt_call("ts_sqlite_anon_index", vec![stmt.clone(), zero_based], Ty::Num, Repr::F64);
                b.into_temp(rv, Ty::Num, Repr::F64)
            };
            bind_operand(b, cx, stmt, param_idx, elem, (*elem_ty).clone(), elem_repr)?;
            let next_i = b.into_temp(
                RValue::Binary(BinOp::Add, Operand::Copy(Place::Local(idx)), Operand::Const(Const::Int(1))),
                Ty::Num,
                Repr::Int,
            );
            b.emit(StmtKind::Assign(Place::Local(idx), RValue::Use(next_i)));
            b.terminate(Term::Goto(head));
            b.start(done);
            continue;
        }
        let Some(e) = cx.call.arguments.get(at).and_then(|a| a.as_expression()) else {
            return err(b.file, cx.span, format!("`{}` takes values, not a spread", cx.name()));
        };
        // The k-th parameter with no name, which is k+1 only where the
        // statement has no named ones.
        let index = if first == 0 {
            Operand::Const(Const::F64(((fixed_count + 1) as f64).to_bits()))
        } else {
            let rv = b.rt_call(
                "ts_sqlite_anon_index",
                vec![stmt.clone(), Operand::Const(Const::F64((fixed_count as f64).to_bits()))],
                Ty::Num,
                Repr::F64,
            );
            b.into_temp(rv, Ty::Num, Repr::F64)
        };
        bind(b, cx, stmt, index, e)?;
        fixed_count += 1;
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
pub fn bigint_flag<'a>(b: &mut Builder<'a>, stmt: &Operand) -> Operand {
    let rv = b.rt_call("ts_sqlite_reads_bigints", vec![stmt.clone()], Ty::Bool, Repr::Int);
    b.into_temp(rv, Ty::Bool, Repr::Int)
}

/// The one `sqlite3_column_*` a column of a `STRICT` table takes, or `None`
/// where nothing was guaranteed and the five-member union is the answer.
fn narrow_reader(kind: Cell) -> Option<(&'static str, Ty)> {
    match kind {
        Cell::Any => None,
        Cell::Int => Some(("ts_sqlite_col_int", Ty::Num)),
        Cell::Real => Some(("ts_sqlite_col_double", Ty::Num)),
        Cell::Text => Some(("ts_sqlite_col_text", Ty::Str)),
        Cell::Blob => Some(("ts_sqlite_col_blob", Ty::TypedArray(crate::ty::Prim::U8))),
    }
}

/// One cell, by whichever of the two the column is.
///
/// A column of a `STRICT` table has a type sqlite enforces at every write, so
/// the reader is settled while compiling and there is no tag on the value and
/// no box under it. Every other column is the five-member union, which is a
/// `sqlite3_column_type` and the compare chain behind it: 3.0 of the 22.0
/// nanoseconds a cell costs, measured, which is what a declared type removes
/// where it is a guarantee rather than a comment.
fn read_cell<'a>(
    b: &mut Builder<'a>,
    stmt: &Operand,
    at: Operand,
    cell: &Ty,
    kind: Cell,
    bigints: &Operand,
) -> R<Operand> {
    if let Some(reader) = narrow_reader(kind) {
        return read_narrow(b, stmt, at, cell, kind, reader, bigints);
    }
    let out = b.temp(cell.clone(), Repr::F64);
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

/// One cell of a column whose type sqlite guarantees.
///
/// No `sqlite3_column_type` and no compare chain: which reader this is was
/// settled where the statement was prepared. A column that still admits `null`
/// pays one test for it, which is the only question a `STRICT` table leaves
/// open, and `null` is where the union it is not was going anyway.
fn read_narrow<'a>(
    b: &mut Builder<'a>,
    stmt: &Operand,
    at: Operand,
    want: &Ty,
    kind: Cell,
    (helper, ty): (&'static str, Ty),
    bigints: &Operand,
) -> R<Operand> {
    let out = b.temp(want.clone(), Repr::F64);
    let join = b.fresh();
    if want.nullish().is_some() {
        let got = b.rt_call(
            "ts_sqlite_col_type",
            vec![stmt.clone(), at.clone()],
            Ty::Num,
            Repr::Int,
        );
        let got = b.into_temp(got, Ty::Num, Repr::Int);
        let cond = b.into_temp(
            RValue::Binary(BinOp::Eq, got, Operand::Const(Const::Int(NULL))),
            Ty::Bool,
            Repr::Int,
        );
        let absent = b.fresh();
        let present = b.fresh();
        b.terminate(Term::If { cond, then: absent, else_: present });
        b.start(absent);
        let (rv, _, _) = b.convert(
            RValue::Use(Operand::Const(Const::Null)),
            Ty::Null,
            Repr::F64,
            want,
            Repr::F64,
        );
        b.emit(StmtKind::Assign(Place::Local(out), rv));
        b.terminate(Term::Goto(join));
        b.start(present);
    }
    // An `INTEGER` is a `number` or a `bigint` wherever `setReadBigInts` can
    // be reached, which is what the row's union says and what this branch is.
    // A program that never writes the name has a `number` here and no branch:
    // the flag it would read is one no call can set.
    if kind == Cell::Int && matches!(want.inner(), Ty::Sum(_)) {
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
        let (rv, _, _) = b.convert(rv, Ty::BigInt, Repr::F64, want, Repr::F64);
        b.emit(StmtKind::Assign(Place::Local(out), rv));
        b.terminate(Term::Goto(join));
        b.start(plain);
    }
    let rv = b.rt_call(helper, vec![stmt.clone(), at], ty.clone(), Repr::F64);
    let (rv, _, _) = b.convert(rv, ty, Repr::F64, want, Repr::F64);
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
pub fn read_row<'a>(
    b: &mut Builder<'a>,
    what: &str,
    span: Span,
    stmt: &Operand,
    row: &Ty,
    bigints: &Operand,
) -> R<Operand> {
    let row_ty = row.clone();
    match row.inner() {
        Ty::Shape(shape) => {
            let Some(sh) = b.a.shapes.get(*shape as usize).cloned() else {
                return err(b.file, span, "a row has no layout");
            };
            let (names, fields) = (sh.keys, sh.fields);
            // Which reader each field takes, in the layout's own order, for a
            // row sqlite described. Empty for every other row, where the cell
            // is the five-member union and one reader answers all of them.
            let cells = b.a.sql_cells.get(shape).cloned().unwrap_or_default();
            // The layout is alphabetical and the statement answers in the
            // order the columns were written, so the cell read at position `i`
            // is stored in the slot the sorted name list gives it. Getting
            // this backwards is silent memory corruption rather than a build
            // failure, which is why `api::record` says the same thing twice.
            let mut slots: Vec<Option<Operand>> = vec![None; fields.len()];
            for (col, name) in names.iter().enumerate() {
                let at = Operand::Const(Const::F64((col as f64).to_bits()));
                let Some(slot) = fields.iter().position(|f| &f.name == name) else {
                    return err(b.file, span, "a result column has no field in its row");
                };
                let want = fields[slot].ty.clone();
                let kind = cells.get(slot).copied().unwrap_or(Cell::Any);
                let value = read_cell(b, stmt, at, &want, kind, bigints)?;
                slots[slot] = Some(value);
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
        // Node's own record, for a statement whose column list this could not
        // read: `SELECT *`, a compound select, a text the program computed.
        //
        // The same cell reads, into a hash table rather than into slots, and
        // the loop this is the loop node runs for every statement. It costs a
        // `sqlite3_column_name` and a hash insert per cell, which is the 371
        // of node's 424 nanoseconds a row that a written-out column list
        // replaces with a store at a known offset. Written second and on
        // purpose: the fast half is the claim and this is the fallback.
        Ty::Dict(cell) => {
            let cell = (**cell).clone();
            let row = b.rt_call(
                "ts_sqlite_row_new",
                vec![elem_ops_operand(&cell)],
                row.clone(),
                Repr::F64,
            );
            let row = b.into_temp(row, row_ty, Repr::F64);
            let n = b.rt_call("ts_sqlite_column_count", vec![stmt.clone()], Ty::Num, Repr::F64);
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
            let name = b.rt_call(
                "ts_sqlite_column_name",
                vec![stmt.clone(), at.clone()],
                Ty::Str,
                Repr::F64,
            );
            let name = b.into_temp(name, Ty::Str, Repr::F64);
            let value = read_cell(b, stmt, at, &cell, Cell::Any, bigints)?;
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
            present: crate::mir::Presence::all(),
            spread: Vec::new(), on_stack: false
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
    let value = read_row(b, cx.name(), cx.span, &stmt, &row, &bigints)?;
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
        RValue::Array { elem: row.clone(), elem_repr: Repr::F64, items: Vec::new(), on_stack: false },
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
    let value = read_row(b, cx.name(), cx.span, &stmt, &row, &bigints)?;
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

/// `stmt.iterate(...)`, which is the statement itself under another type.
///
/// Nothing is read here. The binds happen and the walk is left at its start,
/// and each step is emitted where the rows are consumed, which is what makes
/// this the lazy half of `all`: a `break` leaves the rest of the result
/// unread rather than having built it first.
pub fn iterate<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let (stmt, row) = stmt_of(b, &cx)?;
    begin(b, &cx, &stmt);
    bind_all(b, &cx, &stmt)?;
    let ty = Ty::RowIter(Arc::new(row));
    Ok((RValue::Use(stmt), ty, Repr::F64))
}


/// `db.function(name[, options], fn)`.
///
/// The closure goes into sqlite's own `void *` slot and `sqlite3_user_data`
/// is what gets it back, so there is no trampoline here: what sqlite calls is
/// a C function in `runtime/sqlite.c` that looks the closure up. That slot is
/// the whole difference between this and `ffi.registerCallback`, which hands
/// a bare address to a library that has nowhere to put one.
pub fn function<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let db = cx.receiver(b)?;
    let Some(name) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`function` needs a name to register");
    };
    let (rv, t, r) = b.expr_as(name, &Ty::Str, Repr::F64)?;
    let name = b.materialise(rv, t, r);

    let last = cx.call.arguments.len().saturating_sub(1);
    let opts = if cx.call.arguments.len() == 3 {
        cx.call.arguments.get(1).and_then(|a| a.as_expression())
    } else {
        None
    };
    let flag = |key: &str| -> bool {
        let Some(Expression::ObjectExpression(o)) = opts.map(Expression::without_parentheses)
        else {
            return false;
        };
        o.properties.iter().any(|p| {
            let ObjectPropertyKind::ObjectProperty(p) = p else { return false };
            p.key.static_name().as_deref() == Some(key)
                && matches!(&p.value, Expression::BooleanLiteral(v) if v.value)
        })
    };

    let Some(e) = cx.call.arguments.get(last).and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`function` needs a function to register");
    };
    let arity = match e.without_parentheses() {
        Expression::ArrowFunctionExpression(a) => a.params.items.len(),
        Expression::FunctionExpression(f) => f.params.items.len(),
        _ => return err(b.file, cx.span, "`function` takes a function written out at the call"),
    };
    let (rv, t, r) = b.expr(e)?;
    let closure = b.materialise(rv, t, r);
    // The registration outlives the statement that made it, so it takes a
    // reference of its own: `sqlfn_free` is what gives it back, and sqlite
    // runs that when the function is replaced or the connection closes.
    let dup = b.rt_call("ts_obj_dup", vec![closure.clone()], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(dup));
    // `-1` is sqlite's "any number of arguments", which is what `varargs`
    // asks for; otherwise the parameter list is the arity, exactly as node
    // reads `fn.length`.
    let n = if flag("varargs") { -1f64 } else { arity as f64 };
    let rv = b.rt_call(
        "ts_sqlite_function",
        vec![
            db,
            name,
            Operand::Const(Const::F64(n.to_bits())),
            Operand::Const(Const::Bool(flag("deterministic"))),
            Operand::Const(Const::Bool(flag("directOnly"))),
            Operand::Const(Const::Bool(flag("useBigIntArguments"))),
            closure,
        ],
        Ty::Void,
        Repr::Int,
    );
    Ok((rv, Ty::Void, Repr::Int))
}

/// `db.setAuthorizer(fn)`, which is the same closure-from-C the functions are
/// and needs none of their machinery: the signature is fixed, so there is no
/// arity to read and no cell encoding to hand over.
pub fn authorizer<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let db = cx.receiver(b)?;
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`setAuthorizer` needs a function");
    };
    let (rv, t, r) = b.expr(e)?;
    let closure = b.materialise(rv, t, r);
    // The registration outlives the statement that made it, and sqlite keeps
    // a bare pointer: the connection is what gives this back.
    let dup = b.rt_call("ts_obj_dup", vec![closure.clone()], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(dup));
    let rv = b.rt_call("ts_sqlite_authorizer", vec![db, closure], Ty::Void, Repr::Int);
    Ok((rv, Ty::Void, Repr::Int))
}

/// `db.aggregate(name, options)`.
///
/// The accumulator crosses as one machine word, in whichever form its own type
/// has: a double where it is a number and a pointer otherwise. Which of the
/// two is a constant here, so the runtime's two switches are picked between
/// once at the registration rather than per row.
pub fn aggregate<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let db = cx.receiver(b)?;
    let Some(name) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`aggregate` needs a name to register");
    };
    let (rv, t, r) = b.expr_as(name, &Ty::Str, Repr::F64)?;
    let name = b.materialise(rv, t, r);

    let Some(opts) = cx.call.arguments.get(1).and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`aggregate` needs its options");
    };
    let Expression::ObjectExpression(o) = opts.without_parentheses() else {
        return err(b.file, cx.span, "`aggregate` takes its options written out");
    };
    let mut at: Vec<(String, &'a Expression<'a>)> = Vec::new();
    for p in &o.properties {
        let ObjectPropertyKind::ObjectProperty(p) = p else {
            return err(b.file, cx.span, "`aggregate` options take no spread");
        };
        let Some(key) = p.key.static_name() else {
            return err(b.file, cx.span, "`aggregate` options take a plain name");
        };
        at.push((key.to_string(), &p.value));
    }
    let find = |k: &str| at.iter().find(|(n, _)| n == k).map(|(_, e)| *e);
    let flag = |k: &str| {
        find(k).is_some_and(|e| matches!(e, Expression::BooleanLiteral(v) if v.value))
    };

    let Some(step) = find("step") else {
        return err(b.file, cx.span, "`aggregate` needs a `step`");
    };
    let arity = match step.without_parentheses() {
        Expression::ArrowFunctionExpression(a) => a.params.items.len(),
        Expression::FunctionExpression(f) => f.params.items.len(),
        _ => return err(b.file, cx.span, "`step` has to be written out at the call"),
    };
    let Some(start) = find("start") else {
        return err(b.file, cx.span, "`aggregate` needs a `start`");
    };

    // The accumulator's type, which is `start`'s or what a `start` function
    // answers. It is what decides the machine form and the counting.
    let started = b.node_ty(start.node_id());
    let acc = match started.inner() {
        Ty::Fn(f) => f.ret.clone(),
        other => other.clone(),
    };
    let acc_num = acc.is_num();

    // `start` as a function is called once per aggregation; as a value it is
    // held and every aggregation takes a reference to the same one.
    let (start_fn, start_num, start_ptr) = if matches!(started.inner(), Ty::Fn(_)) {
        let (rv, t, r) = b.expr(start)?;
        let v = b.materialise(rv, t, r);
        let dup = b.rt_call("ts_obj_dup", vec![v.clone()], Ty::Void, Repr::Int);
        b.emit(StmtKind::Eval(dup));
        (v, Operand::Const(Const::F64(0f64.to_bits())), Operand::Const(Const::Undef))
    } else if acc_num {
        let (rv, t, r) = b.expr_as(start, &acc, Repr::F64)?;
        let v = b.materialise(rv, t, r);
        (Operand::Const(Const::Undef), v, Operand::Const(Const::Undef))
    } else {
        let (rv, t, r) = b.expr_as(start, &acc, Repr::F64)?;
        let v = b.materialise(rv, t, r);
        // The accumulator's own pair and not `ts_obj_dup`. Where a count lives
        // is the type's business: a `TsString`'s is its first field and an
        // object the compiler laid out keeps its own in the eight bytes before
        // the pointer, and an interned literal has no header at all. `start:
        // ""` is exactly that, and retaining it the wrong way reads outside
        // the global the literal is.
        if let Some((dup, _)) = crate::own::table::counting_ops(&acc) {
            let call = b.rt_call(dup, vec![v.clone()], Ty::Void, Repr::Int);
            b.emit(StmtKind::Eval(call));
        }
        (Operand::Const(Const::Undef), Operand::Const(Const::F64(0f64.to_bits())), v)
    };

    let (rv, t, r) = b.expr(step)?;
    let step = b.materialise(rv, t, r);
    let dup = b.rt_call("ts_obj_dup", vec![step.clone()], Ty::Void, Repr::Int);
    b.emit(StmtKind::Eval(dup));

    let result = match find("result") {
        Some(e) => {
            let (rv, t, r) = b.expr(e)?;
            let v = b.materialise(rv, t, r);
            let dup = b.rt_call("ts_obj_dup", vec![v.clone()], Ty::Void, Repr::Int);
            b.emit(StmtKind::Eval(dup));
            v
        }
        None => Operand::Const(Const::Undef),
    };

    let n = if flag("varargs") { -1f64 } else { (arity - 1) as f64 };
    let rv = b.rt_call(
        "ts_sqlite_aggregate",
        vec![
            db,
            name,
            Operand::Const(Const::F64(n.to_bits())),
            Operand::Const(Const::Bool(flag("useBigIntArguments"))),
            Operand::Const(Const::Bool(acc_num)),
            // Only where the accumulator is actually counted. `elem_ops` for
            // a `number` answers `ts_elem_int`, whose pair is null because
            // there is nothing to count, and calling through it is a jump to
            // zero rather than the no-op it reads as.
            if crate::own::table::runtime_counts(&acc) {
                elem_ops_operand(&acc)
            } else {
                Operand::Const(Const::Undef)
            },
            start_fn,
            start_num,
            start_ptr,
            step,
            result,
        ],
        Ty::Void,
        Repr::Int,
    );
    Ok((rv, Ty::Void, Repr::Int))
}

/// `db.createSession(options)`.
///
/// Two options and both are names: which attached database to watch and which
/// table, the second's absence meaning every table. Read at the call for the
/// reason every options bag here is, so a key node does not have is an error
/// naming it.
pub fn create_session<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let db = cx.receiver(b)?;
    let mut name = Operand::Const(Const::Str(b.intern("main")));
    let mut table = Operand::Const(Const::Undef);
    if let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) {
        let Expression::ObjectExpression(o) = e.without_parentheses() else {
            return err(
                b.file,
                cx.span,
                "`createSession` takes its options written out, as `{ table: \"t\" }`",
            );
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                return err(b.file, cx.span, "`createSession` options take no spread");
            };
            let key = match p.key.static_name() {
                Some(k) => k.to_string(),
                None => return err(b.file, cx.span, "`createSession` options take a plain name"),
            };
            let (rv, t, r) = b.expr_as(&p.value, &Ty::Str, Repr::F64)?;
            let v = b.materialise(rv, t, r);
            match key.as_str() {
                "db" => name = v,
                "table" => table = v,
                other => {
                    return err(
                        b.file,
                        cx.span,
                        format!(
                            "`createSession` has no `{other}` option; it takes `db` and \
                             `table`"
                        ),
                    )
                }
            }
        }
    }
    let rv = b.rt_call("ts_sqlite_create_session", vec![db, name, table], Ty::Session, Repr::F64);
    Ok((rv, Ty::Session, Repr::F64))
}

/// `db.applyChangeset(changeset, options)`.
///
/// `onConflict` is one of the four constants and not a closure. Node takes
/// either; the closure form is the same mechanism `function` uses and is
/// declared and not built, so a program that writes one is told which.
pub fn apply_changeset<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let db = cx.receiver(b)?;
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`applyChangeset` needs a changeset");
    };
    let (rv, t, r) = b.expr_as(e, &Ty::TypedArray(crate::ty::Prim::U8), Repr::F64)?;
    let bytes = b.materialise(rv, t, r);
    // `SQLITE_CHANGESET_ABORT`, which is what node does with no handler: a
    // conflict stops the apply and the call answers false.
    let mut on_conflict = Operand::Const(Const::F64(2f64.to_bits()));
    if let Some(e) = cx.call.arguments.get(1).and_then(|a| a.as_expression()) {
        let Expression::ObjectExpression(o) = e.without_parentheses() else {
            return err(b.file, cx.span, "`applyChangeset` takes its options written out");
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                return err(b.file, cx.span, "`applyChangeset` options take no spread");
            };
            let key = match p.key.static_name() {
                Some(k) => k.to_string(),
                None => {
                    return err(b.file, cx.span, "`applyChangeset` options take a plain name")
                }
            };
            match key.as_str() {
                "onConflict" => {
                    let (rv, t, r) = b.expr(&p.value)?;
                    if matches!(t.inner(), Ty::Fn(_)) {
                        return err(
                            b.file,
                            cx.span,
                            "`onConflict` as a function is declared and not built; one of \
                             `sqlite.constants`'s four resolutions is what this takes",
                        );
                    }
                    let (rv, t, r) = b.convert(rv, t, r, &Ty::Num, Repr::F64);
                    on_conflict = b.materialise(rv, t, r);
                }
                "filter" => {
                    return err(
                        b.file,
                        cx.span,
                        "`filter` is a function called per table and is declared and not \
                         built",
                    )
                }
                other => {
                    return err(
                        b.file,
                        cx.span,
                        format!("`applyChangeset` has no `{other}` option"),
                    )
                }
            }
        }
    }
    let rv = b.rt_call(
        "ts_sqlite_apply_changeset",
        vec![db, bytes, on_conflict],
        Ty::Bool,
        Repr::Int,
    );
    Ok((rv, Ty::Bool, Repr::Int))
}

/// `stmt.stat(counter[, reset])`.
///
/// The counter is written at the call, so which of `sqlite3_stmt_status`'s
/// numbers it is, is settled here and no string reaches the runtime. A name
/// the set does not hold is already a type error; this is the one place that
/// turns the five it does into their numbers.
pub fn stat<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let stmt = cx.receiver(b)?;
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`stat` needs the name of a counter");
    };
    let Expression::StringLiteral(name) = e.without_parentheses() else {
        return err(
            b.file,
            cx.span,
            "`stat` takes the counter written out: which number it is, is settled \
             while compiling",
        );
    };
    // `sqlite3.h`'s own `SQLITE_STMTSTATUS_*`, which nothing may reorder.
    let which = match name.value.as_str() {
        "sort" => 2,
        "autoindex" => 3,
        "vm_step" => 4,
        "reprepare" => 5,
        "run" => 6,
        "memused" => 99,
        other => {
            return err(
                b.file,
                cx.span,
                format!("`{other}` is not one of the counters node exposes"),
            )
        }
    };
    let reset = match cx.call.arguments.get(1).and_then(|a| a.as_expression()) {
        Some(e) => {
            let (rv, t, r) = b.expr_as(e, &Ty::Bool, Repr::Int)?;
            b.materialise(rv, t, r)
        }
        None => Operand::Const(Const::Bool(false)),
    };
    let rv = b.rt_call(
        "ts_sqlite_stat",
        vec![stmt, Operand::Const(Const::F64((which as f64).to_bits())), reset],
        Ty::Num,
        Repr::F64,
    );
    Ok((rv, Ty::Num, Repr::F64))
}

/// `backup(source, path, options)`, the module's own member.
///
/// Three options and all three are read here: which attached database each
/// side is, and how many pages a step copies. `progress` is node's fourth and
/// is a closure called on the loop thread between steps, which is the callback
/// mechanism again and is declared and not built.
pub fn backup<'a>(b: &mut Builder<'a>, cx: Cx<'a>) -> R<(RValue, Ty, Repr)> {
    let Some(e) = cx.call.arguments.first().and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`backup` needs a database to copy");
    };
    let (rv, t, r) = b.expr_as(e, &Ty::Database, Repr::F64)?;
    let db = b.materialise(rv, t, r);
    let Some(e) = cx.call.arguments.get(1).and_then(|a| a.as_expression()) else {
        return err(b.file, cx.span, "`backup` needs a path to copy to");
    };
    let (rv, t, r) = b.expr_as(e, &Ty::Str, Repr::F64)?;
    let path = b.materialise(rv, t, r);

    let mut source = Operand::Const(Const::Str(b.intern("main")));
    let mut target = Operand::Const(Const::Str(b.intern("main")));
    let mut rate = Operand::Const(Const::F64(100f64.to_bits()));
    if let Some(e) = cx.call.arguments.get(2).and_then(|a| a.as_expression()) {
        let Expression::ObjectExpression(o) = e.without_parentheses() else {
            return err(b.file, cx.span, "`backup` takes its options written out");
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                return err(b.file, cx.span, "`backup` options take no spread");
            };
            let key = match p.key.static_name() {
                Some(k) => k.to_string(),
                None => return err(b.file, cx.span, "`backup` options take a plain name"),
            };
            match key.as_str() {
                "source" | "target" => {
                    let (rv, t, r) = b.expr_as(&p.value, &Ty::Str, Repr::F64)?;
                    let v = b.materialise(rv, t, r);
                    if key == "source" {
                        source = v;
                    } else {
                        target = v;
                    }
                }
                "rate" => {
                    let (rv, t, r) = b.expr_as(&p.value, &Ty::Num, Repr::F64)?;
                    rate = b.materialise(rv, t, r);
                }
                "progress" => {
                    return err(
                        b.file,
                        cx.span,
                        "`progress` is a closure called between steps and is declared \
                         and not built",
                    )
                }
                other => {
                    return err(b.file, cx.span, format!("`backup` has no `{other}` option"))
                }
            }
        }
    }
    let ty = Ty::Promise(Arc::new(Ty::Num));
    let rv = b.rt_call(
        "ts_sqlite_backup",
        vec![db, path, source, target, rate],
        ty.clone(),
        Repr::F64,
    );
    Ok((rv, ty, Repr::F64))
}
