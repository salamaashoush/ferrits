use super::*;
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Range {
    pub lo: i128,
    pub hi: i128,
}

impl Range {
    fn singleton(n: i128) -> Self { Self { lo: n, hi: n } }

    pub(super) fn bits(self) -> u16 {
        let magnitude = (if self.lo < 0 { !self.lo as u128 } else { self.lo as u128 })
            .max(if self.hi < 0 { !self.hi as u128 } else { self.hi as u128 });
        (129 - magnitude.leading_zeros()) as u16
    }

    fn join(self, other: Self) -> Self {
        Self { lo: self.lo.min(other.lo), hi: self.hi.max(other.hi) }
    }

    fn widen(self, other: Self) -> Self {
        let lo = if other.lo < self.lo {
            if other.lo < 0 { i128::MIN >> other.lo.leading_ones().saturating_sub(1) } else { 0 }
        } else { self.lo };
        let hi = if other.hi > self.hi {
            if other.hi >= 0 { i128::MAX >> other.hi.leading_zeros().saturating_sub(1) } else { -1 }
        } else { self.hi };
        Self { lo, hi }
    }
}

fn read(value: &Operand, state: &[Option<Range>]) -> Option<Range> {
    match value {
        Operand::Const(Const::Int(n)) => Some(Range::singleton(i128::from(*n))),
        Operand::Copy(Place::Local(l)) => state[*l as usize],
        _ => None,
    }
}

fn shift(value: Range, count: Range, right: bool) -> Option<Range> {
    if count.lo != count.hi {
        return Some(shift(value, Range::singleton(count.lo), right)?.join(shift(value, Range::singleton(count.hi), right)?));
    }
    let count = if right { count.lo } else { count.lo.checked_neg()? };
    if count >= 127 {
        return Some(Range { lo: if value.lo < 0 { -1 } else { 0 }, hi: if value.hi < 0 { -1 } else { 0 } });
    }
    if count >= 0 { return Some(Range { lo: value.lo >> count, hi: value.hi >> count }); }
    let factor = 1i128.checked_shl(u32::try_from(count.checked_neg()?).ok()?)?;
    if factor <= 0 { return None; }
    Some(Range { lo: value.lo.checked_mul(factor)?, hi: value.hi.checked_mul(factor)? })
}

fn arithmetic(name: &str, a: Range, b: Range) -> Option<Range> {
    let (lo, hi) = match name {
        "ts_bigint_add" => (a.lo.checked_add(b.lo)?, a.hi.checked_add(b.hi)?),
        "ts_bigint_sub" => (a.lo.checked_sub(b.hi)?, a.hi.checked_sub(b.lo)?),
        "ts_bigint_mul" => {
            let ends = [a.lo.checked_mul(b.lo)?, a.lo.checked_mul(b.hi)?, a.hi.checked_mul(b.lo)?, a.hi.checked_mul(b.hi)?];
            (*ends.iter().min()?, *ends.iter().max()?)
        }
        "ts_bigint_div" => {
            let mut ends = Vec::new();
            for divisor in [b.lo, b.hi, -1, 1] {
                if divisor == 0 || divisor < b.lo || divisor > b.hi { continue; }
                ends.extend([a.lo.checked_div(divisor)?, a.hi.checked_div(divisor)?]);
            }
            (*ends.iter().min()?, *ends.iter().max()?)
        }
        "ts_bigint_and" if a.lo >= 0 || b.lo >= 0 => {
            (0, if a.lo < 0 { b.hi } else if b.lo < 0 { a.hi } else { a.hi.min(b.hi) })
        }
        "ts_bigint_shl" | "ts_bigint_shr" => return shift(a, b, name == "ts_bigint_shr"),
        _ => return None,
    };
    Some(Range { lo, hi })
}

struct Analysis<'a> {
    body: &'a Body,
    eligible: Vec<bool>,
    widths: Vec<Option<storage::Width>>,
    returns: &'a HashMap<String, u8>,
    literals: &'a HashMap<u32, i128>,
}

pub(super) struct Bounds {
    pub locals: Vec<Option<Range>>,
    pub divisions: Vec<Option<(Range, Range)>>,
    pub branches: Vec<Option<BlockId>>,
}

impl Analysis<'_> {
    fn value(&self, rv: &RValue, state: &[Option<Range>]) -> Option<Range> {
        if let Some(n) = literal(rv, self.literals) { return Some(Range::singleton(n)); }
        match rv {
            RValue::Use(v) => read(v, state),
            RValue::Load(Place::Local(l)) => state[*l as usize],
            RValue::Call { func: Callee::Runtime("ts_bigint_from_i64"), args } => {
                let width = storage::operand(args.first()?, &self.widths)?;
                let (lo, hi) = width.range();
                Some(match args.first()? {
                    Operand::Const(Const::Int(n)) => Range::singleton(i128::from(*n)),
                    _ => Range { lo, hi },
                })
            }
            RValue::Call { func: Callee::Runtime("ts_bigint_from_u64"), args } => {
                let (lo, hi) = storage::operand(args.first()?, &self.widths)?.range();
                Some(if lo >= 0 { Range { lo, hi } } else { Range { lo: 0, hi: i128::from(u64::MAX) } })
            }
            RValue::Call { func: Callee::Runtime(name), args } if args.len() == 2 => {
                arithmetic(name, read(&args[0], state)?, read(&args[1], state)?)
            }
            RValue::Call { func, .. } => match call_kind(func, self.returns) {
                SIGNED => Some(Range { lo: i128::from(i64::MIN), hi: i128::from(i64::MAX) }),
                UNSIGNED => Some(Range { lo: 0, hi: i128::from(u64::MAX) }),
                NONNEGATIVE => Some(Range { lo: 0, hi: i128::from(i64::MAX) }),
                _ => None,
            },
            _ => None,
        }
    }

    fn assign(&self, l: LocalId, rv: &RValue, state: &mut [Option<Range>]) {
        state[l as usize] = if self.eligible[l as usize] { self.value(rv, state) } else { None };
    }

    fn block(&self, index: usize, mut state: Vec<Option<Range>>, totals: &mut [Option<Range>], seen: &mut [bool], divisions: Option<&mut [Option<(Range, Range)>]>) -> Vec<(BlockId, Vec<Option<Range>>)> {
        let block = &self.body.blocks[index];
        let mut comparisons: HashMap<LocalId, (LocalId, LocalId)> = HashMap::default();
        let mut predicates: HashMap<LocalId, (BinOp, LocalId, LocalId)> = HashMap::default();
        let note = |l: LocalId, state: &[Option<Range>], totals: &mut [Option<Range>], seen: &mut [bool]| {
            let l = l as usize;
            totals[l] = if !seen[l] { state[l] } else { totals[l].zip(state[l]).map(|(a, b)| a.join(b)) };
            seen[l] = true;
        };
        for stmt in &block.stmts {
            if let Some(l) = crate::mir::statement_effects(&stmt.kind).1 {
                comparisons.retain(|key, (a, b)| *key != l && *a != l && *b != l);
                predicates.retain(|key, (_, a, b)| *key != l && *a != l && *b != l);
                if let StmtKind::Assign(Place::Local(_), rv) = &stmt.kind {
                    if let RValue::Call { func: Callee::Runtime("ts_bigint_cmp"), args } = rv
                        && let [Operand::Copy(Place::Local(a)), Operand::Copy(Place::Local(b))] = args.as_slice()
                        && self.eligible[*a as usize] && self.eligible[*b as usize] && *a != l && *b != l
                    { comparisons.insert(l, (*a, *b)); }
                    if let RValue::Binary(op, Operand::Copy(Place::Local(cmp)), Operand::Const(Const::Int(0))) = rv
                        && let Some(&(a, b)) = comparisons.get(cmp)
                    { predicates.insert(l, (*op, a, b)); }
                    self.assign(l, rv, &mut state);
                } else { state[l as usize] = None; }
                note(l, &state, totals, seen);
            }
        }
        if let Some(divisions) = divisions
            && let Term::Call { func: Callee::Runtime("ts_bigint_div" | "ts_bigint_rem"), args, .. } = &block.term
            && let [a, b] = args.as_slice()
        {
            divisions[index] = read(a, &state).zip(read(b, &state));
        }
        let mut edges = Vec::new();
        for next in block.term.successors() {
            let mut edge = state.clone();
            if let Term::If { cond, then, else_ } = &block.term
                && then != else_
                && let Some((op, a, b)) = cond.local().and_then(|l| predicates.get(&l)).copied()
            {
                let op = if next == *then { op } else { match op {
                    BinOp::Lt => BinOp::Ge, BinOp::Le => BinOp::Gt, BinOp::Gt => BinOp::Le, BinOp::Ge => BinOp::Lt,
                    BinOp::Eq => BinOp::Ne, BinOp::Ne => BinOp::Eq, _ => op,
                } };
                if !refine(&mut edge, op, a, b) { continue; }
            }
            if let Some(l) = crate::mir::terminator_writes(&block.term) {
                if let Term::Call { func, args, ret, .. } = &block.term {
                    if next == *ret {
                        self.assign(l, &RValue::Call { func: func.clone(), args: args.clone() }, &mut edge);
                        note(l, &edge, totals, seen);
                    }
                } else { edge[l as usize] = None; note(l, &edge, totals, seen); }
            }
            edges.push((next, edge));
        }
        edges
    }
}

fn refine(state: &mut [Option<Range>], op: BinOp, a: LocalId, b: LocalId) -> bool {
    if a == b { return !matches!(op, BinOp::Lt | BinOp::Gt | BinOp::Ne); }
    let (Some(mut left), Some(mut right)) = (state[a as usize], state[b as usize]) else { return true; };
    match op {
        BinOp::Lt | BinOp::Le => {
            let strict = i128::from(op == BinOp::Lt);
            let (Some(hi), Some(lo)) = (right.hi.checked_sub(strict), left.lo.checked_add(strict)) else { return false; };
            left.hi = left.hi.min(hi);
            right.lo = right.lo.max(lo);
        }
        BinOp::Gt | BinOp::Ge => return refine(state, if op == BinOp::Gt { BinOp::Lt } else { BinOp::Le }, b, a),
        BinOp::Eq => {
            left = Range { lo: left.lo.max(right.lo), hi: left.hi.min(right.hi) };
            right = left;
        }
        BinOp::Ne => return left.lo != left.hi || right.lo != right.hi || left.lo != right.lo,
        _ => return true,
    }
    if left.lo > left.hi || right.lo > right.hi { return false; }
    state[a as usize] = Some(left);
    state[b as usize] = Some(right);
    true
}

pub(super) fn bounds(body: &Body, returns: &HashMap<String, u8>, numbers: &storage::Returns, literals: &HashMap<u32, i128>) -> Bounds {
    let count = body.locals.len();
    let mut analysis = Analysis {
        body,
        eligible: body.locals.iter().map(|l| l.ty == Ty::BigInt && !l.boxed && !l.cell && l.borrows.is_none()).collect(),
        widths: storage::bounds(body, numbers), returns, literals,
    };
    if !analysis.eligible.iter().any(|&e| e)
        || body.blocks.len().saturating_mul(count) > 2_000_000
    {
        return Bounds {
            locals: vec![None; count],
            divisions: vec![None; body.blocks.len()],
            branches: vec![None; body.blocks.len()],
        };
    }
    for l in uninitialised_reads(body) { analysis.eligible[l as usize] = false; }
    let mut incoming = vec![None; body.blocks.len()];
    incoming[0] = Some(vec![None; count]);
    let mut work = VecDeque::from([0]);
    let mut queued = vec![false; body.blocks.len()];
    queued[0] = true;
    let mut ignored = vec![None; count];
    let mut seen = vec![false; count];
    while let Some(index) = work.pop_front() {
        queued[index] = false;
        for (next, edge) in analysis.block(index, incoming[index].clone().unwrap(), &mut ignored, &mut seen, None) {
            let next = next as usize;
            let changed = if let Some(old) = &mut incoming[next] {
                let mut changed = false;
                for (to, from) in old.iter_mut().zip(edge) {
                    let joined = to.zip(from).map(|(a, b)| a.widen(b));
                    changed |= *to != joined;
                    *to = joined;
                }
                changed
            } else { incoming[next] = Some(edge); true };
            if changed && !queued[next] { queued[next] = true; work.push_back(next); }
        }
    }
    let mut totals = vec![None; count];
    let mut divisions = vec![None; body.blocks.len()];
    let mut branches = vec![None; body.blocks.len()];
    seen.fill(false);
    for (index, state) in incoming.into_iter().enumerate() {
        if let Some(state) = state {
            let edges = analysis.block(index, state, &mut totals, &mut seen, Some(&mut divisions));
            if matches!(body.blocks[index].term, Term::If { .. })
                && let [(next, _)] = edges.as_slice()
            { branches[index] = Some(*next); }
        }
    }
    for &l in &body.params { totals[l as usize] = None; }
    Bounds { locals: totals, divisions, branches }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assign(local: LocalId, rv: RValue) -> Stmt {
        Stmt::new(StmtKind::Assign(Place::Local(local), rv), oxc_span::Span::default())
    }

    fn from_i64(value: Operand) -> RValue {
        RValue::Call { func: Callee::Runtime("ts_bigint_from_i64"), args: vec![value] }
    }

    fn guarded_division() -> (Body, LocalId, LocalId, BlockId, BlockId) {
        let mut body = Body::new("quotient".into(), (Ty::BigInt, Repr::F64));
        let input = body.new_local(Ty::Num, Repr::Int, None);
        body.params.push(input);
        let value = body.new_local(Ty::BigInt, Repr::F64, None);
        let zero = body.new_local(Ty::BigInt, Repr::F64, None);
        let divisor = body.new_local(Ty::BigInt, Repr::F64, None);
        let cmp = body.new_local(Ty::Num, Repr::Int, None);
        let cond = body.new_local(Ty::Bool, Repr::Int, None);
        let quotient = body.new_local(Ty::BigInt, Repr::F64, None);
        let entry = body.new_block();
        let positive = body.new_block();
        let other = body.new_block();
        let done = body.new_block();
        body.blocks[entry as usize].stmts = vec![
            assign(value, from_i64(local(input))),
            assign(zero, from_i64(int(0))),
            assign(divisor, from_i64(int(3))),
            assign(cmp, RValue::Call { func: Callee::Runtime("ts_bigint_cmp"), args: vec![local(value), local(zero)] }),
            assign(cond, RValue::Binary(BinOp::Gt, local(cmp), int(0))),
        ];
        body.blocks[entry as usize].term = Term::If { cond: local(cond), then: positive, else_: other };
        body.blocks[positive as usize].term = Term::Call {
            func: Callee::Runtime("ts_bigint_div"), args: vec![local(value), local(divisor)],
            dest: Some(Place::Local(quotient)), ret: done, unwind: None,
        };
        body.blocks[other as usize].term = Term::Return(Some(local(zero)));
        body.blocks[done as usize].term = Term::Return(Some(local(quotient)));
        (body, value, divisor, positive, other)
    }

    fn unsigned_divisions(body: &Body) -> usize {
        body.blocks.iter().flat_map(|b| &b.stmts).filter(|stmt| {
            matches!(&stmt.kind, StmtKind::Assign(_, RValue::Integer { expr, .. })
                if matches!(expr.op, IntegerOp::UnsignedDivision { .. }))
        }).count()
    }

    #[test]
    fn positive_site_does_not_change_whole_local_signed_storage() {
        let (mut body, value, _, positive, _) = guarded_division();
        let facts = bounds(&body, &HashMap::default(), &storage::Returns::default(), &HashMap::default());
        assert_eq!(facts.locals[value as usize], Some(Range { lo: i128::from(i64::MIN), hi: i128::from(i64::MAX) }));
        assert_eq!(facts.divisions[positive as usize], Some((
            Range { lo: 1, hi: i128::from(i64::MAX) }, Range::singleton(3),
        )));
        let returns = super::super::return_kinds(std::slice::from_ref(&body), &HashMap::default(), &storage::Returns::default(), &[]);
        assert_eq!(returns.get("quotient"), Some(&NONNEGATIVE));
        super::super::promote(&mut body, &HashMap::default(), &storage::Returns::default(), &HashMap::default());
        assert_eq!(unsigned_divisions(&body), 1);
    }

    #[test]
    fn reassignment_and_joins_do_not_keep_positive_site_facts() {
        for variant in 0..3 {
            let (mut body, value, divisor, positive, other) = guarded_division();
            match variant {
                0 => body.blocks[positive as usize].stmts.push(assign(value, from_i64(int(-17)))),
                1 => body.blocks[positive as usize].stmts.push(assign(divisor, from_i64(int(-3)))),
                _ => body.blocks[other as usize].term = Term::Goto(positive),
            }
            let facts = bounds(&body, &HashMap::default(), &storage::Returns::default(), &HashMap::default());
            let (a, b) = facts.divisions[positive as usize].unwrap();
            assert!(a.lo < 0 || b.lo < 0);
            let returns = super::super::return_kinds(std::slice::from_ref(&body), &HashMap::default(), &storage::Returns::default(), &[]);
            assert_eq!(returns.get("quotient"), Some(&SIGNED));
            super::super::promote(&mut body, &HashMap::default(), &storage::Returns::default(), &HashMap::default());
            assert_eq!(unsigned_divisions(&body), 0);
        }
    }

    #[test]
    fn return_summary_rejects_mixed_signed_and_full_unsigned_values() {
        let mut body = Body::new("mixed".into(), (Ty::BigInt, Repr::F64));
        let input = body.new_local(Ty::Num, Repr::Int, None);
        body.params.push(input);
        let full = body.new_local(Ty::BigInt, Repr::F64, None);
        let negative = body.new_local(Ty::BigInt, Repr::F64, None);
        let cond = body.new_local(Ty::Bool, Repr::Int, None);
        body.params.push(cond);
        let entry = body.new_block();
        let yes = body.new_block();
        let no = body.new_block();
        body.blocks[entry as usize].stmts = vec![
            assign(full, RValue::Call { func: Callee::Runtime("ts_bigint_from_u64"), args: vec![local(input)] }),
            assign(negative, from_i64(int(-1))),
        ];
        body.blocks[entry as usize].term = Term::If { cond: local(cond), then: yes, else_: no };
        body.blocks[yes as usize].term = Term::Return(Some(local(full)));
        body.blocks[no as usize].term = Term::Return(Some(local(full)));
        let returns = super::super::return_kinds(std::slice::from_ref(&body), &HashMap::default(), &storage::Returns::default(), &[]);
        assert_eq!(returns.get("mixed"), Some(&UNSIGNED));
        body.blocks[no as usize].term = Term::Return(Some(local(negative)));
        let returns = super::super::return_kinds(std::slice::from_ref(&body), &HashMap::default(), &storage::Returns::default(), &[]);
        assert!(!returns.contains_key("mixed"));
    }

    fn bounded_shift_branch() -> (Body, BlockId, BlockId, BlockId, LocalId) {
        let mut body = Body::new("bounded_branch".into(), (Ty::BigInt, Repr::F64));
        let input = body.new_local(Ty::Num, Repr::Int, None);
        let unknown = body.new_local(Ty::BigInt, Repr::F64, None);
        body.params.extend([input, unknown]);
        let value = body.new_local(Ty::BigInt, Repr::F64, None);
        let amount = body.new_local(Ty::BigInt, Repr::F64, None);
        let shifted = body.new_local(Ty::BigInt, Repr::F64, None);
        let zero = body.new_local(Ty::BigInt, Repr::F64, None);
        let cmp = body.new_local(Ty::Num, Repr::Int, None);
        let condition = body.new_local(Ty::Bool, Repr::Int, None);
        let entry = body.new_block();
        let compare = body.new_block();
        let impossible = body.new_block();
        let bounded = body.new_block();
        let unwind = body.new_block();
        body.blocks[entry as usize].stmts = vec![
            assign(value, RValue::Call { func: Callee::Runtime("ts_bigint_from_u64"), args: vec![local(input)] }),
            assign(amount, from_i64(int(128))),
        ];
        body.blocks[entry as usize].term = Term::Call {
            func: Callee::Runtime("ts_bigint_shr"), args: vec![local(value), local(amount)],
            dest: Some(Place::Local(shifted)), ret: compare, unwind: Some(unwind),
        };
        body.blocks[compare as usize].stmts = vec![
            assign(zero, from_i64(int(0))),
            assign(cmp, RValue::Call { func: Callee::Runtime("ts_bigint_cmp"), args: vec![local(shifted), local(zero)] }),
            assign(condition, RValue::Binary(BinOp::Ne, local(cmp), int(0))),
        ];
        body.blocks[compare as usize].term = Term::If { cond: local(condition), then: impossible, else_: bounded };
        body.blocks[impossible as usize].term = Term::Return(Some(local(unknown)));
        body.blocks[bounded as usize].term = Term::Return(Some(local(zero)));
        body.blocks[unwind as usize].term = Term::Resume;
        (body, compare, impossible, bounded, zero)
    }

    #[test]
    fn impossible_bigint_branch_no_longer_hides_bounded_returns() {
        let (mut body, compare, impossible, bounded, _) = bounded_shift_branch();
        let returns = HashMap::default();
        let numbers = storage::Returns::default();
        assert!(!super::super::return_kinds(std::slice::from_ref(&body), &returns, &numbers, &[]).contains_key("bounded_branch"));
        assert!(super::super::prune_branches(std::slice::from_mut(&mut body), &returns, &numbers, &[]));
        assert!(matches!(body.blocks[compare as usize].term, Term::Goto(next) if next == bounded));
        assert!(matches!(body.blocks[impossible as usize].term, Term::Unreachable));
        assert_eq!(body.blocks[compare as usize].stmts.len(), 3);
        assert!(matches!(body.blocks[0].term,
            Term::Call { func: Callee::Runtime("ts_bigint_shr"), ret, unwind: Some(4), .. } if ret == compare));
        assert!(matches!(body.blocks[4].term, Term::Resume));
        assert_eq!(super::super::return_kinds(std::slice::from_ref(&body), &returns, &numbers, &[]).get("bounded_branch"), Some(&NONNEGATIVE));
        assert!(!super::super::prune_branches(std::slice::from_mut(&mut body), &returns, &numbers, &[]));
    }

    #[test]
    fn captured_values_and_invalidated_comparisons_do_not_prune() {
        for captured in [false, true] {
            let (mut body, compare, _, _, zero) = bounded_shift_branch();
            if captured { body.locals[zero as usize].cell = true; }
            else { body.blocks[compare as usize].stmts.insert(2, assign(zero, from_i64(int(7)))); }
            assert!(!super::super::prune_branches(std::slice::from_mut(&mut body), &HashMap::default(), &storage::Returns::default(), &[]));
            assert!(matches!(body.blocks[compare as usize].term, Term::If { .. }));
        }
    }

    #[test]
    fn singleton_equality_and_self_comparisons_refute_only_impossible_edges() {
        for value in [i128::MIN, -1, 0, 1, i128::MAX] {
            let state = vec![Some(Range::singleton(value)), Some(Range::singleton(value))];
            assert!(!refine(&mut state.clone(), BinOp::Ne, 0, 1));
            assert!(refine(&mut state.clone(), BinOp::Eq, 0, 1));
            if value < i128::MAX {
                let mut different = vec![Some(Range::singleton(value)), Some(Range::singleton(value + 1))];
                assert!(refine(&mut different, BinOp::Ne, 0, 1));
                assert!(!refine(&mut different, BinOp::Eq, 0, 1));
            }
        }
        for op in [BinOp::Eq, BinOp::Ge, BinOp::Le] {
            assert!(refine(&mut [None], op, 0, 0));
        }
        for op in [BinOp::Ne, BinOp::Gt, BinOp::Lt] {
            assert!(!refine(&mut [None], op, 0, 0));
        }
        assert!(refine(&mut [Some(Range { lo: -1, hi: 1 }), Some(Range::singleton(0))], BinOp::Ne, 0, 1));
    }

    #[test]
    fn loop_first_iteration_is_not_a_proof_for_later_iterations() {
        let mut body = Body::new("mixed_loop".into(), (Ty::BigInt, Repr::F64));
        let value = body.new_local(Ty::BigInt, Repr::F64, None);
        let zero = body.new_local(Ty::BigInt, Repr::F64, None);
        let one = body.new_local(Ty::BigInt, Repr::F64, None);
        let limit = body.new_local(Ty::BigInt, Repr::F64, None);
        let cmp = body.new_local(Ty::Num, Repr::Int, None);
        let condition = body.new_local(Ty::Bool, Repr::Int, None);
        for _ in 0..6 { body.new_block(); }
        body.blocks[0].stmts = vec![assign(value, from_i64(int(0))), assign(zero, from_i64(int(0))),
            assign(one, from_i64(int(1))), assign(limit, from_i64(int(3)))];
        body.blocks[0].term = Term::Goto(1);
        body.blocks[1].stmts = vec![
            assign(cmp, RValue::Call { func: Callee::Runtime("ts_bigint_cmp"), args: vec![local(value), local(zero)] }),
            assign(condition, RValue::Binary(BinOp::Ne, local(cmp), int(0))),
        ];
        body.blocks[1].term = Term::If { cond: local(condition), then: 2, else_: 3 };
        body.blocks[2].term = Term::Goto(4);
        body.blocks[3].term = Term::Goto(4);
        body.blocks[4].stmts = vec![
            assign(value, RValue::Call { func: Callee::Runtime("ts_bigint_add"), args: vec![local(value), local(one)] }),
            assign(cmp, RValue::Call { func: Callee::Runtime("ts_bigint_cmp"), args: vec![local(value), local(limit)] }),
            assign(condition, RValue::Binary(BinOp::Lt, local(cmp), int(0))),
        ];
        body.blocks[4].term = Term::If { cond: local(condition), then: 1, else_: 5 };
        body.blocks[5].term = Term::Return(Some(local(value)));
        assert!(!super::super::prune_branches(std::slice::from_mut(&mut body), &HashMap::default(), &storage::Returns::default(), &[]));
        assert!(matches!(body.blocks[1].term, Term::If { .. }));
        assert!(matches!(body.blocks[4].term, Term::If { .. }));
    }

    #[test]
    fn widening_contains_both_ranges() {
        for lo in -33..=33 {
            for hi in lo..=33 {
                let before = Range { lo, hi };
                for n in [-128, -65, -1, 0, 1, 63, 128] {
                    let after = before.widen(Range::singleton(n));
                    assert!(after.lo <= lo.min(n) && after.hi >= hi.max(n));
                }
            }
        }
    }

    #[test]
    fn variable_shifts_contain_each_result() {
        for lo in -9..=9 {
            for hi in lo..=9 {
                for count_lo in -3..=3 {
                    for count_hi in count_lo..=3 {
                        for right in [false, true] {
                            let range = shift(Range { lo, hi }, Range { lo: count_lo, hi: count_hi }, right).unwrap();
                            for n in lo..=hi {
                                for count in count_lo..=count_hi {
                                    let count = if right { count } else { -count };
                                    let value = if count >= 0 { n >> count } else { n << -count };
                                    assert!(range.lo <= value && range.hi >= value);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn bounds_do_not_wrap_at_signed_limits() {
        assert!(arithmetic("ts_bigint_add", Range::singleton(i128::MAX), Range::singleton(1)).is_none());
        assert!(arithmetic("ts_bigint_div", Range::singleton(i128::MIN), Range::singleton(-1)).is_none());
        assert!(shift(Range::singleton(1), Range::singleton(127), false).is_none());
        assert_eq!(shift(Range { lo: i128::MIN, hi: i128::MAX }, Range::singleton(128), true), Some(Range { lo: -1, hi: 0 }));
        assert_eq!(Range { lo: i128::MIN, hi: i128::MAX }.bits(), 128);
        assert_eq!(Range { lo: -1, hi: 0 }.bits(), 1);
    }
}
