//! Invariants the MIR has to satisfy, checked between passes.
//!
//! Once the representation is a graph, the way a bug shows up changes. A pass
//! that inserts a release on the wrong edge, or leaves a block without a
//! terminator, or names a local that no longer exists, produces something that
//! still emits and then misbehaves at runtime. That is the most expensive kind
//! of bug to chase, so every pass is checked against these on the way out
//! under `--verify-mir`, and in the test suites always.
//!
//! This is deliberately cheap and structural. It does not typecheck: `infer.rs`
//! already did that. It checks that the graph is a graph.

#![allow(dead_code)]


use rustc_hash::FxHashSet as HashSet;
use crate::mir::*;

pub struct Problem {
    pub body: String,
    pub where_: String,
    pub msg: String,
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}: {}", self.body, self.where_, self.msg)
    }
}

pub fn verify(body: &Body) -> Result<(), Vec<Problem>> {
    let mut p = Vec::new();
    let nlocals = body.locals.len() as LocalId;
    let nblocks = body.blocks.len() as BlockId;

    if body.blocks.is_empty() {
        p.push(problem(body, "body", "has no blocks"));
        return Err(p);
    }

    let pads = crate::mir::pad_blocks(body);
    let plain_preds = crate::mir::plain_branch_targets(body);

    // Every closure entry takes the count the caller wrote as its last
    // parameter, so every call through one has to pass it. `Builder::call_with`
    // refuses a closure callee outright and `closure_call` is what appends it,
    // but a `RValue::Call` written out by hand goes through neither: one in
    // `ferrits:parallel`'s reducer did, and the argument that landed in the
    // count's register was the accumulator. The count is a constant at every
    // call site, so a last argument that is not one is that mistake.
    for (i, b) in body.blocks.iter().enumerate() {
        let calls = b
            .stmts
            .iter()
            .filter_map(|s| match &s.kind {
                crate::mir::StmtKind::Assign(_, rv) | crate::mir::StmtKind::Eval(rv) => Some(rv),
                _ => None,
            })
            .filter_map(|rv| match rv {
                RValue::Call { func, args } => Some((func, args)),
                _ => None,
            })
            .chain(match &b.term {
                crate::mir::Term::Call { func, args, .. } => Some((func, args)),
                _ => None,
            });
        for (func, args) in calls {
            if !matches!(
                func,
                Callee::Closure(_) | Callee::Lambda { .. } | Callee::Bound { .. }
            ) {
                continue;
            }
            // A count is an integer: a constant at nearly every call site, and
            // a local where it is handed on, which is what an adapter does
            // with the one it was itself called with and what `apply` does
            // with the array's length.
            match args.last() {
                Some(crate::mir::Operand::Const(crate::mir::Const::Int(_))) => {}
                Some(crate::mir::Operand::Copy(crate::mir::Place::Local(l)))
                    if body.locals.get(*l as usize).is_some_and(|d| {
                        d.ty.is_num() && body.repr_of(*l) == crate::ty::Repr::Int
                    }) => {}
                _ => p.push(problem(
                    body,
                    &format!("bb{i}"),
                    "calls a closure without the count the caller wrote; use `closure_call`",
                )),
            }
        }
    }

    for (i, b) in body.blocks.iter().enumerate() {
        let bid = i as BlockId;
        let at_blk = At::Block(i);

        // A block reached by control flow must say where control goes next.
        // `Unreachable` is legal only where the builder proved it.
        for s in body.successors(bid) {
            if s >= nblocks {
                p.push(problem_at(body, at_blk, &format!("jumps to bb{s}, which does not exist")));
            }
        }
        // A landing pad is entered by the unwinder, not by a branch, so LLVM
        // requires every way in to be an unwind edge. Mixing the two is IR
        // that fails the verifier rather than a wrong answer, and the pass
        // that separates them runs after the release pass, so check it here.
        if pads.contains(&bid) && plain_preds.contains(&bid) {
            p.push(problem_at(
                body,
                at_blk,
                "is both a landing pad and an ordinary branch target",
            ));
        }

        for (j, st) in b.stmts.iter().enumerate() {
            let at = At::Stmt(i, j);
            match &st.kind {
                StmtKind::Assign(place, rv) => {
                    check_place(body, place, nlocals, at, &mut p);
                    check_rvalue(body, rv, nlocals, at, &mut p);
                }
                StmtKind::Eval(rv) => check_rvalue(body, rv, nlocals, at, &mut p),
                StmtKind::Dup(o) | StmtKind::Drop(o) => {
                    check_operand(body, o, nlocals, at, &mut p);
                    // Counting a value that is not counted is always a bug: it
                    // means the pass decided a number or a boolean was a heap
                    // reference.
                    if let Some(l) = o.local() {
                        // A boxed local holds a cell, which is an allocation
                        // whatever it holds, so its own type says nothing.
                        let boxed = l < nlocals && body.locals[l as usize].cell;
                        if l < nlocals && !boxed && !rc_managed(body.ty_of(l)) {
                            p.push(problem_at(
                                body,
                                at,
                                &format!(
                                    "reference counts _{l}, which is {} and not counted",
                                    body.ty_of(l)
                                ),
                            ));
                        }
                    }
                }
                StmtKind::StorageLive(l) | StmtKind::StorageDead(l) => {
                    if *l >= nlocals {
                        p.push(problem_at(body, at, &format!("names _{l}, which does not exist")));
                    }
                }
            }
        }

        let at = At::Term(i);
        match &b.term {
            Term::If { cond, .. } => check_operand(body, cond, nlocals, at, &mut p),
            Term::Switch { scrutinee, arms, .. } => {
                check_operand(body, scrutinee, nlocals, at, &mut p);
                let mut seen_ints: HashSet<i64> = HashSet::default();
                let mut seen_other: HashSet<String> = HashSet::default();
                for (c, _) in arms {
                    let dup = match c {
                        Const::Int(v) => !seen_ints.insert(*v),
                        _ => !seen_other.insert(format!("{c}")),
                    };
                    if dup {
                        p.push(problem_at(body, at, &format!("switches on {c} twice")));
                    }
                }
            }
            Term::Call { func, args, dest, .. } => {
                for a in args {
                    check_operand(body, a, nlocals, at, &mut p);
                }
                if let Callee::Bound { witness, view, .. } = func {
                    check_operand(body, witness, nlocals, at, &mut p);
                    if let Some(l) = witness.local()
                        && let Some(d) = body.locals.get(l as usize)
                        && let crate::ty::Ty::Iface(v) = d.ty.inner()
                        && *v != *view
                    {
                        p.push(problem_at(
                            body,
                            at,
                            &format!("Callee::Bound view {view} does not match witness type Iface({v})"),
                        ));
                    }
                }
                if let Some(d) = dest {
                    check_place(body, d, nlocals, at, &mut p);
                }
            }
            Term::Await { promise, dest, .. } => {
                check_operand(body, promise, nlocals, at, &mut p);
                if let Some(d) = dest {
                    check_place(body, d, nlocals, at, &mut p);
                }
            }
            Term::Return(Some(o)) | Term::Throw { value: o, .. } | Term::Yield { value: o, .. } => {
                check_operand(body, o, nlocals, at, &mut p)
            }
            Term::Goto(_) | Term::Return(None) | Term::Resume | Term::Park
            | Term::Unreachable => {}
        }
    }

    // A block nothing reaches is dead weight the emitter would still have to
    // write out, and usually means a pass forgot to rewire an edge.
    let reachable: HashSet<BlockId> = body.rpo().into_iter().collect();
    for i in 0..nblocks {
        if !reachable.contains(&i) && !body.blocks[i as usize].stmts.is_empty() {
            p.push(problem(body, &format!("bb{i}"), "is unreachable but has statements"));
        }
    }

    // Every parameter has to be a local, and the first ones, since the emitter
    // reads them positionally.
    for (i, &param) in body.params.iter().enumerate() {
        if param != i as LocalId {
            p.push(problem(
                body,
                "params",
                &format!("parameter {i} is _{param}; parameters must be the first locals"),
            ));
        }
    }

    if p.is_empty() {
        Ok(())
    } else {
        Err(p)
    }
}

#[derive(Clone, Copy)]
enum At {
    Block(usize),
    Stmt(usize, usize),
    Term(usize),
}

impl At {
    fn format(self) -> String {
        match self {
            At::Block(i) => format!("bb{i}"),
            At::Stmt(i, j) => format!("bb{i}[{j}]"),
            At::Term(i) => format!("bb{i}.term"),
        }
    }
}

fn problem_at(body: &Body, where_: At, msg: &str) -> Problem {
    Problem { body: body.name.clone(), where_: where_.format(), msg: msg.into() }
}

fn problem(body: &Body, where_: &str, msg: &str) -> Problem {
    Problem { body: body.name.clone(), where_: where_.into(), msg: msg.into() }
}

fn check_place(body: &Body, place: &Place, n: LocalId, at: At, p: &mut Vec<Problem>) {
    let bad = |l: LocalId, p: &mut Vec<Problem>| {
        p.push(problem_at(body, at, &format!("names _{l}, which does not exist")));
    };
    match place {
        Place::Local(l) | Place::Cell(l) => {
            if *l >= n {
                bad(*l, p);
            }
        }
        Place::Field { base, .. } => {
            if *base >= n {
                bad(*base, p);
            }
        }
        Place::Index { base, index } => {
            if *base >= n {
                bad(*base, p);
            }
            check_operand(body, index, n, at, p);
        }
        Place::Global(_) => {}
    }
}

fn check_operand(body: &Body, o: &Operand, n: LocalId, at: At, p: &mut Vec<Problem>) {
    if let Some(place) = o.place() {
        check_place(body, place, n, at, p);
    }
}

fn integer_valid(expr: &IntegerExpr, args: usize) -> bool {
    if !(1..=128).contains(&expr.width) { return false; }
    match &expr.op {
        IntegerOp::Words { low, high } => *low < args
            && (high.is_some() == (expr.width > 64))
            && high.is_none_or(|high| high < args),
        IntegerOp::Binary(op, a, b) => (matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor)
            || (expr.width <= 64 || expr.width == 128) && matches!(op, BinOp::Div | BinOp::Rem
                | BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge))
            && a.width == expr.width && b.width == expr.width
            && integer_valid(a, args) && integer_valid(b, args),
        IntegerOp::UnsignedDivision { dividend, divisor, .. } => (expr.width <= 64 || expr.width == 128)
            && dividend.width == expr.width && divisor.width == expr.width
            && integer_valid(dividend, args) && integer_valid(divisor, args),
        IntegerOp::WordDivision { dividend, divisor, .. } => expr.width == 128
            && dividend.width == 128 && divisor.width == 64
            && integer_valid(dividend, args) && integer_valid(divisor, args),
        IntegerOp::Unary { value, .. } => value.width == expr.width && integer_valid(value, args),
        IntegerOp::Shift { right, value } => right.unsigned_abs() <= 128
            && i64::from(value.width) == i64::from(expr.width) + (*right).max(0)
            && integer_valid(value, args),
        IntegerOp::ArithmeticShift { right, value } => *right < expr.width
            && value.width == expr.width && integer_valid(value, args),
        IntegerOp::DynamicShift { value, count, .. } => (expr.width <= 64 || expr.width == 128)
            && (count.width <= 64 || count.width == 128) && value.width == expr.width
            && integer_valid(value, args) && integer_valid(count, args),
        IntegerOp::Truncate(value) => expr.width < value.width && integer_valid(value, args),
    }
}

fn check_rvalue(body: &Body, rv: &RValue, n: LocalId, at: At, p: &mut Vec<Problem>) {
    match rv {
        RValue::Integer { expr, args, .. } => {
            if expr.width > 64 || !integer_valid(expr, args.len()) {
                p.push(problem_at(body, at, "invalid integer expression width, operation or argument"));
            }
            for arg in args { check_operand(body, arg, n, at, p); }
        }
        // A static address the emitter wrote, which reads no local.
        RValue::FfiPool(_) | RValue::NativeNew { .. } => {}
        RValue::NapiFrom(x) => {
            check_operand(body, &x.0, n, at, p);
            check_operand(body, &x.3, n, at, p);
        }
        RValue::NapiInto(x) => check_operand(body, &x.0, n, at, p),
        RValue::NapiExports(_) => {}
        RValue::NapiNew(x) => {
            check_operand(body, &x.0, n, at, p);
            for a in &x.1 {
                check_operand(body, a, n, at, p);
            }
            check_operand(body, &x.2, n, at, p);
        }
        RValue::NapiCall(x) => {
            check_operand(body, &x.0, n, at, p);
            check_operand(body, &x.1, n, at, p);
            for a in &x.2 {
                check_operand(body, a, n, at, p);
            }
            check_operand(body, &x.3, n, at, p);
        }
        RValue::Use(o)
        | RValue::Unary(_, o)
        | RValue::Len(o)
        | RValue::Member { of: o, .. }
        | RValue::IsInstance { value: o, .. }
        | RValue::IsExactClass { value: o, .. }
        | RValue::UnionTag { value: o, .. }
        | RValue::UnionIndex(o)
        | RValue::SumTag(o)
        | RValue::DescIs { value: o, .. }
        | RValue::DescWord(o)
        | RValue::DescId(o)
        | RValue::SumRetag { value: o, .. }
        | RValue::SumGet { value: o, .. }
        | RValue::SumNew { value: o, .. }
        | RValue::ViewOf { value: o, .. }
        | RValue::Recast { value: o, .. }
        | RValue::IfaceIdentity(o)
        | RValue::NewCell(o)
        | RValue::Box(o, _)
        | RValue::Unbox(o, _)
        | RValue::ToBits(o)
        | RValue::FromBits(o, _) => check_operand(body, o, n, at, p),
        RValue::IfaceNew { value: o, on_stack, unwrapped, .. } => {
            check_operand(body, o, n, at, p);
            if *on_stack && *unwrapped {
                p.push(problem_at(body, at, "IfaceNew cannot be both on_stack and unwrapped"));
            }
        }
        RValue::Cast { val, .. } => check_operand(body, val, n, at, p),
        RValue::Binary(_, a, b) => {
            check_operand(body, a, n, at, p);
            check_operand(body, b, n, at, p);
        }
        RValue::Tuple { items, length, .. } => {
            check_operand(body, length, n, at, p);
            for item in items { check_operand(body, item, n, at, p); }
        }
        RValue::Object { fields, spread, .. } => {
            for x in fields {
                check_operand(body, x, n, at, p);
            }
            for (word, _) in spread {
                check_operand(body, word, n, at, p);
            }
        }
        RValue::New { args: xs, .. }
        | RValue::Array { items: xs, .. }
        | RValue::Closure { env: xs, .. }
        | RValue::ConcatN(xs)
        | RValue::AppendN(xs) => {
            for x in xs {
                check_operand(body, x, n, at, p);
            }
        }
        RValue::Call { args, func } => {
            for a in args {
                check_operand(body, a, n, at, p);
            }
            if let Callee::Virtual { recv, .. }
            | Callee::Closure(recv)
            | Callee::Bound { witness: recv, .. }
            | Callee::Lambda { closure: recv, .. } = func
            {
                check_operand(body, recv, n, at, p);
            }
            if let Callee::Bound { witness, view, .. } = func
                && let Some(l) = witness.local()
                && let Some(d) = body.locals.get(l as usize)
                && let crate::ty::Ty::Iface(v) = d.ty.inner()
                && *v != *view
            {
                p.push(problem_at(
                    body,
                    at,
                    &format!("Callee::Bound view {view} does not match witness type Iface({v})"),
                ));
            }
        }
        RValue::Load(place) => check_place(body, place, n, at, p),
    }
}

/// Every value read after the last write to it must have been written, on
/// every path that reaches the read.
///
/// This catches a pass that deleted an
/// assignment it should have kept, which is the shape of bug a release
/// inserter produces when it moves a value it should have copied.
pub fn check_initialised(body: &Body) -> Result<(), Vec<Problem>> {
    let mut p = Vec::new();
    let n = body.locals.len();
    let preds = body.predecessors();

    // Forward dataflow: a local is definitely-written at a point when it was
    // written on every path reaching it.
    //
    // The meet is intersection, so every block other than the entry starts
    // optimistically at "everything written" and the iteration only removes.
    // Starting them empty instead would let a loop's back edge hold the head
    // at empty forever, and every read in a loop would be reported.
    let mut entry_state: Vec<Vec<bool>> = vec![vec![true; n]; body.blocks.len()];
    entry_state[ENTRY as usize] = vec![false; n];
    for &param in &body.params {
        entry_state[ENTRY as usize][param as usize] = true;
    }

    let order = body.rpo();
    let mut changed = true;
    let mut rounds = 0;
    while changed && rounds < 100 {
        changed = false;
        rounds += 1;
        for &b in &order {
            let st = if b == ENTRY {
                entry_state[ENTRY as usize].clone()
            } else {
                match preds.get(&b) {
                    Some(ps) if !ps.is_empty() => {
                        let mut acc = vec![true; n];
                        for &pb in ps {
                            let out = block_out(body, pb, &entry_state[pb as usize]);
                            for i in 0..n {
                                acc[i] &= out[i];
                            }
                        }
                        acc
                    }
                    // Nothing reaches this block, so nothing is written on the
                    // way in. Unreachable code is reported separately.
                    _ => vec![false; n],
                }
            };
            if st != entry_state[b as usize] {
                entry_state[b as usize] = st;
                changed = true;
            }
        }
    }

    for (i, blk) in body.blocks.iter().enumerate() {
        let mut st = entry_state[i].clone();
        for (j, s) in blk.stmts.iter().enumerate() {
            let at = format!("bb{i}[{j}]");
            reads_of_stmt(&s.kind, &mut |l| {
                if (l as usize) < n && !st[l as usize] {
                    p.push(problem(body, &at, &format!("reads _{l} before it is written")));
                }
            });
            if let StmtKind::Assign(Place::Local(l), _) = &s.kind {
                st[*l as usize] = true;
            }
        }
    }

    if p.is_empty() {
        Ok(())
    } else {
        Err(p)
    }
}

fn block_out(body: &Body, b: BlockId, entry: &[bool]) -> Vec<bool> {
    let mut st = entry.to_vec();
    for s in &body.blocks[b as usize].stmts {
        if let StmtKind::Assign(Place::Local(l), _) = &s.kind {
            st[*l as usize] = true;
        }
    }
    if let Term::Call { dest: Some(Place::Local(l)), .. }
    | Term::Await { dest: Some(Place::Local(l)), .. } = &body.blocks[b as usize].term
    {
        st[*l as usize] = true;
    }
    st
}

fn reads_of_stmt(k: &StmtKind, f: &mut impl FnMut(LocalId)) {
    let mut op = |o: &Operand| {
        if let Some(l) = o.local() {
            f(l);
        }
    };
    match k {
        StmtKind::Assign(_, rv) | StmtKind::Eval(rv) => reads_of_rvalue(rv, &mut op),
        StmtKind::Dup(o) | StmtKind::Drop(o) => op(o),
        StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => {}
    }
}

fn reads_of_rvalue(rv: &RValue, op: &mut impl FnMut(&Operand)) {
    match rv {
        RValue::FfiPool(_) | RValue::NativeNew { .. } => {}
        RValue::NapiFrom(x) => {
            op(&x.0);
            op(&x.3);
        }
        RValue::NapiInto(x) => op(&x.0),
        RValue::NapiExports(_) => {}
        RValue::NapiNew(x) => {
            op(&x.0);
            for a in &x.1 {
                op(a);
            }
            op(&x.2);
        }
        RValue::NapiCall(x) => {
            op(&x.0);
            op(&x.1);
            for a in &x.2 {
                op(a);
            }
            op(&x.3);
        }
        RValue::Use(o)
        | RValue::Unary(_, o)
        | RValue::Len(o)
        | RValue::Member { of: o, .. }
        | RValue::IsInstance { value: o, .. }
        | RValue::IsExactClass { value: o, .. }
        | RValue::UnionTag { value: o, .. }
        | RValue::UnionIndex(o)
        | RValue::SumTag(o)
        | RValue::DescIs { value: o, .. }
        | RValue::DescWord(o)
        | RValue::DescId(o)
        | RValue::SumRetag { value: o, .. }
        | RValue::SumGet { value: o, .. }
        | RValue::SumNew { value: o, .. }
        | RValue::IfaceNew { value: o, .. }
        | RValue::ViewOf { value: o, .. }
        | RValue::Recast { value: o, .. }
        | RValue::IfaceIdentity(o)
        | RValue::NewCell(o)
        | RValue::Box(o, _)
        | RValue::Unbox(o, _)
        | RValue::ToBits(o)
        | RValue::FromBits(o, _) => op(o),
        RValue::Cast { val, .. } => op(val),
        RValue::Binary(_, a, b) => {
            op(a);
            op(b);
        }
        RValue::Tuple { items, length, .. } => {
            op(length);
            for item in items { op(item); }
        }
        RValue::Object { fields, spread, .. } => {
            for x in fields {
                op(x);
            }
            for (word, _) in spread {
                op(word);
            }
        }
        RValue::New { args: xs, .. }
        | RValue::Array { items: xs, .. }
        | RValue::Closure { env: xs, .. }
        | RValue::ConcatN(xs)
        | RValue::Integer { args: xs, .. }
        | RValue::AppendN(xs) => {
            for x in xs {
                op(x);
            }
        }
        RValue::Call { args, .. } => {
            for a in args {
                op(a);
            }
        }
        RValue::Load(_) => {}
    }
}
