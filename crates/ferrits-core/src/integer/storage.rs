use super::*;

mod known;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Width {
    pub bits: u8,
    pub signed: bool,
}

pub(super) const FULL: Width = Width { bits: 64, signed: true };
pub type Returns = HashMap<String, Width>;

impl Width {
    pub(super) fn range(self) -> (i128, i128) {
        if self.signed {
            let half = 1i128 << (self.bits - 1);
            (-half, half - 1)
        } else { (0, (1i128 << self.bits) - 1) }
    }

    pub(super) fn containing(lo: i128, hi: i128) -> Self {
        if lo < i64::MIN as i128 || hi > i64::MAX as i128 { return FULL; }
        let signed = lo < 0;
        let positive = if hi < 0 { 0 } else { 128 - hi.leading_zeros() };
        let negative = if signed { 128 - (!lo).leading_zeros() } else { 0 };
        let bits = (positive.max(negative) + u32::from(signed)).max(1) as u8;
        Self { bits, signed }
    }

    pub(super) fn join(self, other: Self) -> Self {
        let (a, b) = self.range();
        let (c, d) = other.range();
        Self::containing(a.min(c), b.max(d))
    }
}

pub(super) fn operand(value: &Operand, widths: &[Option<Width>]) -> Option<Width> {
    match value {
        Operand::Const(Const::Int(n)) => Some(Width::containing(*n as i128, *n as i128)),
        Operand::Const(Const::F64(bits)) => {
            let n = f64::from_bits(*bits);
            Some(if n.abs() < 9007199254740992.0 && n.trunc() == n { Width::containing(n as i128, n as i128) } else { FULL })
        }
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => widths[*l as usize],
        _ => Some(FULL),
    }
}

pub(super) fn value(rv: &RValue, widths: &[Option<Width>]) -> Option<Width> {
    value_with(rv, widths, &|_, _| None)
}

/// A field's width where the caller knows one, by its owner and index.
type FieldWidth<'a> = &'a dyn Fn(&FieldOwner, u32) -> Option<Width>;

fn value_with(rv: &RValue, widths: &[Option<Width>], field: FieldWidth) -> Option<Width> {
    let width = match rv {
        RValue::Load(Place::Field { owner, index, .. }) => return Some(field(owner, *index).unwrap_or(FULL)),
        RValue::Use(v) => return operand(v, widths),
        RValue::Cast { op: CastOp::IntToF64, val } => return operand(val, widths),
        // A double this tracks holds an integer exactly, so converting it
        // keeps its width.
        RValue::Cast { op: CastOp::F64ToInt, val } => return operand(val, widths),
        RValue::Load(Place::Local(l)) => return widths[*l as usize],
        RValue::Unary(UnOp::Trunc32, _) => Width { bits: 32, signed: true },
        RValue::Unary(UnOp::ToUint32, _) => Width { bits: 32, signed: false },
        RValue::Unary(UnOp::Neg, v) => {
            let (lo, hi) = operand(v, widths)?.range();
            Width::containing(-hi, -lo)
        }
        RValue::Unary(UnOp::BitNot, v) => {
            let (lo, hi) = operand(v, widths)?.range();
            Width::containing(!hi, !lo)
        }
        RValue::Binary(op, a, b) => {
            let a = operand(a, widths)?;
            let b = operand(b, widths)?;
            let (lo, hi) = a.range();
            let (left, right) = b.range();
            match op {
                BinOp::Add => Width::containing(lo + left, hi + right),
                BinOp::Sub => Width::containing(lo - right, hi - left),
                BinOp::Mul => {
                    let ends = [lo * left, lo * right, hi * left, hi * right];
                    Width::containing(*ends.iter().min().unwrap(), *ends.iter().max().unwrap())
                }
                BinOp::BitAnd if !a.signed || !b.signed => {
                    let bits = if a.signed { b.bits } else if b.signed { a.bits } else { a.bits.min(b.bits) };
                    Width { bits, signed: false }
                }
                BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor => a.join(b),
                BinOp::Div => Width::containing(-lo.abs().max(hi.abs()), lo.abs().max(hi.abs())),
                BinOp::Rem => {
                    let magnitude = lo.abs().max(hi.abs()).min(left.abs().max(right.abs()).saturating_sub(1));
                    Width::containing(if lo < 0 { -magnitude } else { 0 }, if hi > 0 { magnitude } else { 0 })
                }
                _ => FULL,
            }
        }
        RValue::Integer { expr, args, signed } => return known::width(expr, args, *signed, widths),
        _ => FULL,
    };
    Some(width)
}

fn call_width(func: &Callee, returns: &Returns) -> Width {
    if let Callee::Static(name) = func { returns.get(name.trim_start_matches('@')).copied().unwrap_or(FULL) }
    else { FULL }
}

pub(super) fn bounds(body: &Body, returns: &Returns) -> Vec<Option<Width>> {
    bounds_with(body, returns, &|_, _| None)
}

fn bounds_with(body: &Body, returns: &Returns, field: FieldWidth) -> Vec<Option<Width>> {
    bounds_params(body, returns, field, &[], false)
}

/// `bounds` with what is known of the parameters, `None` for one that is not.
/// `doubles` follows a `number` held as a double where it carries an integer
/// exactly, which only the field proof asks for.
fn bounds_params(body: &Body, returns: &Returns, field: FieldWidth, params: &[Option<Width>], doubles: bool) -> Vec<Option<Width>> {
    let uninit: Vec<LocalId> = uninitialised_reads(body).into_iter().collect();
    bounds_params_with_uninit(body, returns, field, params, doubles, &uninit)
}

fn bounds_params_with_uninit(
    body: &Body,
    returns: &Returns,
    field: FieldWidth,
    params: &[Option<Width>],
    doubles: bool,
    uninit: &[LocalId],
) -> Vec<Option<Width>> {
    let mut widths: Vec<Option<Width>> = body.locals.iter().map(|l| {
        if l.ty.is_num() && (doubles || l.repr == Repr::Int) && !l.boxed && !l.cell && l.borrows.is_none() { None }
        else { Some(FULL) }
    }).collect();
    // A double is followed only through what carries an integer exactly: a
    // copy, a field or slot read, a widened integer and an integral constant.
    // Its arithmetic is not an integer's, so anything else is unbounded.
    let exact = |rv: &RValue| matches!(rv,
        RValue::Use(_) | RValue::Load(_) | RValue::Cast { op: CastOp::IntToF64, .. });
    for (i, &l) in body.params.iter().enumerate() {
        widths[l as usize] = Some(params.get(i).copied().flatten().unwrap_or(FULL));
    }
    for &l in uninit { widths[l as usize] = Some(FULL); }
    if !widths.iter().any(Option::is_none) {
        return widths;
    }
    for finish_cycles in [false, true] {
        if finish_cycles {
            let mut filled = false;
            for width in &mut widths {
                if width.is_none() {
                    *width = Some(FULL);
                    filled = true;
                }
            }
            if !filled {
                break;
            }
        }
        loop {
            let mut changed = false;
            for block in &body.blocks {
                for stmt in &block.stmts {
                    if let StmtKind::Assign(Place::Local(l), rv) = &stmt.kind {
                        if widths[*l as usize] == Some(FULL) {
                            continue;
                        }
                        if let Some(width) = if let RValue::Call { func, .. } = rv { Some(call_width(func, returns)) }
                            else if body.locals[*l as usize].repr == Repr::F64 && !exact(rv) { Some(FULL) }
                            else { value_with(rv, &widths, field) }
                        {
                            let slot = &mut widths[*l as usize];
                            let joined = Some(slot.map_or(width, |old| old.join(width)));
                            if *slot != joined {
                                *slot = joined;
                                changed = true;
                            }
                        }
                    }
                }
                if let Some(l) = crate::mir::terminator_writes(&block.term)
                    && widths[l as usize] != Some(FULL)
                {
                    let width = if let Term::Call { func, .. } = &block.term { call_width(func, returns) } else { FULL };
                    let slot = &mut widths[l as usize];
                    let joined = Some(slot.map_or(width, |old| old.join(width)));
                    if *slot != joined {
                        *slot = joined;
                        changed = true;
                    }
                }
            }
            if !changed { break; }
        }
    }
    widths
}

pub fn returns(bodies: &[Body]) -> Returns {
    let candidates: Vec<usize> = bodies
        .iter()
        .enumerate()
        .filter(|(_, b)| b.ret.0.is_num() && b.ret.1 == Repr::Int && !b.returns_bits)
        .map(|(i, _)| i)
        .collect();
    let mut returns: Returns = candidates.iter().map(|&i| (bodies[i].name.clone(), FULL)).collect();
    if candidates.is_empty() {
        return returns;
    }
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
    let max_threads = cores.clamp(1, if candidates.len() > 4096 { 8 } else { 16 });
    let uninits: Vec<Vec<LocalId>> = if candidates.len() >= 128 && max_threads > 1 {
        let threads = (candidates.len() / 64).min(max_threads).max(1);
        let chunk_len = candidates.len().div_ceil(threads);
        std::thread::scope(|s| {
            let handles: Vec<_> = candidates
                .chunks(chunk_len)
                .map(|slice| {
                    s.spawn(move || {
                        slice
                            .iter()
                            .map(|&bi| uninitialised_reads(&bodies[bi]).into_iter().collect())
                            .collect::<Vec<Vec<LocalId>>>()
                    })
                })
                .collect();
            let mut merged = Vec::with_capacity(candidates.len());
            for h in handles {
                merged.extend(h.join().expect("integer uninit worker panicked"));
            }
            merged
        })
    } else {
        candidates
            .iter()
            .map(|&bi| uninitialised_reads(&bodies[bi]).into_iter().collect())
            .collect()
    };
    let mut callers: HashMap<&str, Vec<usize>> = HashMap::default();
    for (ci, &bi) in candidates.iter().enumerate() {
        let body = &bodies[bi];
        for block in &body.blocks {
            for stmt in &block.stmts {
                if let StmtKind::Assign(_, RValue::Call { func: Callee::Static(n), .. })
                    | StmtKind::Eval(RValue::Call { func: Callee::Static(n), .. }) = &stmt.kind
                {
                    let target = n.trim_start_matches('@');
                    if returns.contains_key(target) {
                        callers.entry(target).or_default().push(ci);
                    }
                }
            }
            if let Term::Call { func: Callee::Static(n), .. } = &block.term {
                let target = n.trim_start_matches('@');
                if returns.contains_key(target) {
                    callers.entry(target).or_default().push(ci);
                }
            }
        }
    }
    let eval_one = |ci: usize, returns: &Returns| -> Width {
        let body = &bodies[candidates[ci]];
        let no_field = |_: &FieldOwner, _: u32| None;
        let widths = bounds_params_with_uninit(body, returns, &no_field, &[], false, &uninits[ci]);
        let mut result: Option<Width> = None;
        for block in &body.blocks {
            if let Term::Return(value) = &block.term {
                let width = value.as_ref().and_then(|v| operand(v, &widths)).unwrap_or(FULL);
                result = Some(result.map_or(width, |old| old.join(width)));
            }
        }
        result.unwrap_or(FULL)
    };
    let mut in_queue = vec![false; candidates.len()];
    let mut frontier: Vec<usize> = (0..candidates.len()).collect();
    while !frontier.is_empty() {
        let computed: Vec<(usize, Width)> = if frontier.len() >= 32 && max_threads > 1 {
            let threads = (frontier.len() / 16).min(max_threads).max(1);
            let chunk_len = frontier.len().div_ceil(threads);
            let returns_ref = &returns;
            let eval_ref = &eval_one;
            std::thread::scope(|s| {
                let handles: Vec<_> = frontier
                    .chunks(chunk_len)
                    .map(|slice| {
                        s.spawn(move || {
                            slice.iter().map(|&ci| (ci, eval_ref(ci, returns_ref))).collect::<Vec<_>>()
                        })
                    })
                    .collect();
                let mut merged = Vec::with_capacity(frontier.len());
                for h in handles {
                    merged.extend(h.join().expect("integer returns worker panicked"));
                }
                merged
            })
        } else {
            frontier.iter().map(|&ci| (ci, eval_one(ci, &returns))).collect()
        };
        let mut next_frontier = Vec::new();
        for (ci, next) in computed {
            let name = &bodies[candidates[ci]].name;
            let prev = returns.get(name).copied().unwrap_or(FULL);
            if next != prev {
                returns.insert(name.clone(), next);
                if let Some(cs) = callers.get(name.as_str()) {
                    for &caller in cs {
                        if !in_queue[caller] {
                            in_queue[caller] = true;
                            next_frontier.push(caller);
                        }
                    }
                }
            }
        }
        for &ci in &next_frontier {
            in_queue[ci] = false;
        }
        frontier = next_frontier;
    }
    returns
}

pub fn locals(body: &Body, returns: &Returns) -> Vec<Option<Width>> {
    bounds(body, returns).into_iter().map(|width| {
        width.filter(|w| w.bits <= 32).map(|w| Width {
            bits: if w.bits <= 8 { 8 } else if w.bits <= 16 { 16 } else { 32 },
            signed: w.signed,
        })
    }).collect()
}

/// The class fields held in 32 bits: a `number` every store into which,
/// anywhere in the program, writes a value a signed 32-bit integer holds.
///
/// A field is eight bytes because a `number` is, and a checker's nodes keep
/// five that `| 0` or an enum already confine to 32 bits, a kind, flags, two
/// positions and an id: a quarter of every node. Each is stored truncated and
/// loaded sign-extended, which is the same value, so nothing but the layout
/// changes.
///
/// The proof is a greatest fixpoint over two kinds of claim: that a field is
/// narrow, and that a parameter is, for a function every call to which the
/// program spells out: one nothing holds as a value or reaches through a
/// witness, called directly or through a vtable slot whose implementations
/// are all checked. Everything starts claimed, a read of a
/// claimed field or parameter counts as 32 bits, and a store or a call
/// argument not proved withdraws its claim, until nothing is withdrawn. Field
/// claims are keyed by the hierarchy's root and the index, which a subclass
/// inherits.
pub fn fields(
    bodies: &[Body],
    a: &crate::infer::Analysis,
    returns: &Returns,
    witnesses: &std::collections::BTreeMap<String, WitnessTable>,
    envs: &[Vec<EnvSlot>],
) -> rustc_hash::FxHashSet<(String, u32)> {
    use rustc_hash::FxHashSet as HashSet;
    let root_of = |c: &str| -> String {
        let mut root = c.to_string();
        for _ in 0..=a.classes.len() {
            match a.classes.get(&root).and_then(|info| info.base.clone()) {
                Some(b) => root = b,
                None => break,
            }
        }
        root
    };
    let mut roots: HashMap<String, String> = HashMap::default();
    for name in a.classes.keys() {
        roots.insert(name.clone(), root_of(name));
    }
    // A class over a runtime value keeps its fields in a block that value
    // owns, which this does not lay out.
    let native = |c: &str| {
        let mut cur = Some(c.to_string());
        while let Some(n) = cur {
            let Some(info) = a.classes.get(&n) else { return true };
            if info.native.is_some() { return true; }
            cur = info.base.clone();
        }
        false
    };
    let mut narrow: HashSet<(String, u32)> = HashSet::default();
    let mut wide: HashSet<(String, u32)> = HashSet::default();
    for (name, info) in &a.classes {
        let root = roots[name].clone();
        for (i, f) in info.fields.iter().enumerate() {
            let key = (root.clone(), i as u32);
            if f.ty == Ty::Num && f.repr == Repr::Int && !native(name) {
                narrow.insert(key);
            } else {
                wide.insert(key);
            }
        }
    }
    for key in &wide {
        narrow.remove(key);
    }
    // A closure's captured numbers, which only its own creation and stores
    // into the slot write, under a layout every closure with the same slots
    // shares. Never narrowed in memory: claimed so a value read back out of
    // one, which is how a callback hands a kind to a constructor, stays known.
    let env_key = |shape: u32| format!("env#{shape}");
    for (shape, slots) in envs.iter().enumerate() {
        for (i, slot) in slots.iter().enumerate() {
            if slot.ty.is_num() && !slot.cell {
                narrow.insert((env_key(shape as u32), i as u32));
            }
        }
    }
    // The functions whose every caller is visible: named only as a direct
    // call, and a constructor or not a method, so no vtable or witness holds
    // it either.
    let mut valued: HashSet<String> = HashSet::default();
    // A witness's rows are called through its table, from wherever the
    // structural value went.
    for w in witnesses.values() {
        for n in w.entries.iter().chain(&w.properties).flatten().chain(&w.value) {
            valued.insert(n.trim_start_matches('@').to_string());
        }
    }
    let note = |o: &Operand, valued: &mut HashSet<String>| {
        if let Operand::Const(Const::FnRef(n)) = o { valued.insert(n.trim_start_matches('@').to_string()); }
    };
    for body in bodies {
        for block in &body.blocks {
            for stmt in &block.stmts {
                let rv = match &stmt.kind {
                    StmtKind::Assign(_, rv) | StmtKind::Eval(rv) => rv,
                    _ => continue,
                };
                if let RValue::Closure { func, .. } | RValue::Member { func, .. } = rv {
                    valued.insert(func.trim_start_matches('@').to_string());
                }
                if let RValue::Call { func: Callee::Lambda { func, .. }, .. } = rv {
                    valued.insert(func.trim_start_matches('@').to_string());
                }
                crate::mir::rvalue_reads(rv, &mut |o| note(o, &mut valued));
            }
            match &block.term {
                Term::Call { func, args, .. } => {
                    if let Callee::Lambda { func, .. } = func { valued.insert(func.trim_start_matches('@').to_string()); }
                    for o in args { note(o, &mut valued); }
                }
                Term::Return(Some(o)) | Term::Throw { value: o, .. } | Term::Yield { value: o, .. } => note(o, &mut valued),
                Term::Await { promise, .. } => note(promise, &mut valued),
                Term::If { cond, .. } => note(cond, &mut valued),
                Term::Switch { scrutinee, .. } => note(scrutinee, &mut valued),
                _ => {}
            }
        }
    }
    // A virtual call reaches every implementation of its slot, which is what
    // each of them is checked against.
    let impls = |class: &str, slot: u32| -> Vec<String> {
        let Some(ci) = a.classes.get(class) else { return Vec::new() };
        let Some(m) = slot.checked_sub(2).and_then(|i| ci.vslots.get(i as usize)) else { return Vec::new() };
        crate::infer::Infer::method_impls(a, class, m)
            .into_iter()
            .map(|n| n.trim_start_matches('@').to_string())
            .collect()
    };
    let callable = |b: &Body| {
        !valued.contains(&b.name)
            && !b.is_entry && !b.is_worker && !b.is_teardown && !b.is_async && !b.is_generator
            && b.coroutine.is_none() && b.env_shape.is_none() && !b.env_borrowed
    };
    // Claimed parameters by body, true where claimed.
    let mut params: HashMap<String, Vec<bool>> = HashMap::default();
    for b in bodies.iter().filter(|b| callable(b)) {
        let claims = b.params.iter().map(|&p| {
            let l = &b.locals[p as usize];
            l.ty == Ty::Num && l.repr == Repr::Int && !l.boxed && !l.cell
        }).collect();
        params.insert(b.name.clone(), claims);
    }
    let key_of = |owner: &FieldOwner, index: u32| -> Option<(String, u32)> {
        match owner {
            FieldOwner::Class(c) => roots.get(c).map(|r| (r.clone(), index)),
            FieldOwner::Env(shape) => Some((env_key(*shape), index)),
            _ => None,
        }
    };
    let fits = |w: Width| w.bits <= 32 && (w.signed || w.bits <= 31);
    let n32 = Width { bits: 32, signed: true };
    // And what a function answers, for the same reason: `this.token()` is a
    // field read behind a call.
    let mut answers: HashSet<String> = bodies.iter()
        .filter(|b| b.ret.0.is_num() && b.ret.1 == Repr::Int && !b.returns_bits)
        .map(|b| b.name.clone())
        .collect();
    // A round withdraws what a body's widths fail, and a body's widths are
    // decided by its own parameters, the fields it loads and the answers of
    // what it calls. A body none of whose inputs lost a claim last round has
    // the widths it had, which the claims still standing already passed, so
    // only the bodies reading a withdrawn claim are read again.
    let mut by_name: HashMap<&str, Vec<usize>> = HashMap::default();
    let mut by_field: HashMap<(String, u32), Vec<usize>> = HashMap::default();
    let mut by_callee: HashMap<&str, Vec<usize>> = HashMap::default();
    for (at, body) in bodies.iter().enumerate() {
        by_name.entry(body.name.as_str()).or_default().push(at);
        for block in &body.blocks {
            for stmt in &block.stmts {
                let (StmtKind::Assign(_, rv) | StmtKind::Eval(rv)) = &stmt.kind else { continue };
                match rv {
                    RValue::Load(Place::Field { owner, index, .. }) => {
                        if let Some(key) = key_of(owner, *index) {
                            by_field.entry(key).or_default().push(at);
                        }
                    }
                    RValue::Call { func: Callee::Static(n), .. } => {
                        by_callee.entry(n.trim_start_matches('@')).or_default().push(at);
                    }
                    _ => {}
                }
            }
            if let Term::Call { func: Callee::Static(n), .. } = &block.term {
                by_callee.entry(n.trim_start_matches('@')).or_default().push(at);
            }
        }
    }
    let mut dirty = vec![true; bodies.len()];
    let uninit_cache: Vec<std::cell::OnceCell<Vec<LocalId>>> =
        std::iter::repeat_with(std::cell::OnceCell::new).take(bodies.len()).collect();
    loop {
        let mut rets: Returns = returns.clone();
        for name in &answers {
            rets.insert(name.clone(), n32);
        }
        let returns = &rets;
        let mut gone_answers: Vec<String> = Vec::new();
        let mut gone: Vec<(String, u32)> = Vec::new();
        let mut gone_params: Vec<(String, usize)> = Vec::new();
        for (at, body) in bodies.iter().enumerate() {
            if !std::mem::replace(&mut dirty[at], false) {
                continue;
            }
            let field = |owner: &FieldOwner, index: u32| {
                key_of(owner, index).filter(|k| narrow.contains(k)).map(|_| n32)
            };
            let own: Vec<Option<Width>> = params.get(&body.name)
                .map(|c| c.iter().map(|&n| n.then_some(n32)).collect())
                .unwrap_or_default();
            // Most bodies store no claimed field and call nothing claimed, and
            // the dataflow is the cost of each round: run only where read.
            let widths = std::cell::OnceCell::new();
            let uninit_slot = &uninit_cache[at];
            let widths = || widths.get_or_init(|| {
                let uninit = uninit_slot.get_or_init(|| uninitialised_reads(body).into_iter().collect());
                bounds_params_with_uninit(body, returns, &field, &own, true, uninit)
            });
            if answers.contains(&body.name) {
                for block in &body.blocks {
                    if let Term::Return(value) = &block.term
                        && !value.as_ref().and_then(|v| operand(v, widths())).is_some_and(fits)
                    {
                        gone_answers.push(body.name.clone());
                        break;
                    }
                }
            }
            let arg_fits = |o: &Operand| operand(o, widths()).is_some_and(fits);
            let check_call = |name: &str, args: &[Operand], skip: usize, gone_params: &mut Vec<(String, usize)>| {
                let name = name.trim_start_matches('@');
                let Some(claims) = params.get(name) else { return };
                for (i, &claimed) in claims.iter().enumerate() {
                    if !claimed || i < skip { continue; }
                    match args.get(i - skip) {
                        Some(o) if arg_fits(o) => {}
                        _ => gone_params.push((name.to_string(), i)),
                    }
                }
            };
            for block in &body.blocks {
                for stmt in &block.stmts {
                    let rv = match &stmt.kind {
                        StmtKind::Assign(_, rv) | StmtKind::Eval(rv) => rv,
                        _ => continue,
                    };
                    if let RValue::Closure { env, env_shape, .. } = rv {
                        for (i, o) in env.iter().enumerate() {
                            let key = (env_key(*env_shape), i as u32);
                            if narrow.contains(&key) && !operand(o, widths()).is_some_and(fits) {
                                gone.push(key);
                            }
                        }
                    }
                    match rv {
                        RValue::Call { func: Callee::Static(n), args } => check_call(n, args, 0, &mut gone_params),
                        RValue::Call { func: Callee::Virtual { class, slot, .. }, args } => {
                            for n in impls(class, *slot) {
                                check_call(&n, args, 0, &mut gone_params);
                            }
                        }
                        RValue::New { class, args, ctor: true, .. } => check_call(&format!("ts.{class}.ctor"), args, 1, &mut gone_params),
                        _ => {}
                    }
                    let StmtKind::Assign(Place::Field { owner, index, .. }, rv) = &stmt.kind else { continue };
                    let Some(key) = key_of(owner, *index).filter(|k| narrow.contains(k)) else { continue };
                    let width = if let RValue::Call { func, .. } = rv {
                        Some(call_width(func, returns))
                    } else {
                        value_with(rv, widths(), &field)
                    };
                    if !width.is_some_and(fits) {
                        gone.push(key);
                    }
                }
                match &block.term {
                    Term::Call { func: Callee::Static(n), args, .. } => check_call(n, args, 0, &mut gone_params),
                    Term::Call { func: Callee::Virtual { class, slot, .. }, args, .. } => {
                        for n in impls(class, *slot) {
                            check_call(&n, args, 0, &mut gone_params);
                        }
                    }
                    _ => {}
                }
                if let Term::Call { func, dest: Some(Place::Field { owner, index, .. }), .. } = &block.term
                    && let Some(key) = key_of(owner, *index).filter(|k| narrow.contains(k))
                    && !fits(call_width(func, returns))
                {
                    gone.push(key);
                }
                if let Term::Await { dest: Some(Place::Field { owner, index, .. }), .. } = &block.term
                    && let Some(key) = key_of(owner, *index)
                {
                    gone.push(key);
                }
            }
        }
        if gone.is_empty() && gone_params.is_empty() && gone_answers.is_empty() {
            break;
        }
        let mut changed = false;
        let mut touch = |readers: Option<&Vec<usize>>| {
            for &at in readers.into_iter().flatten() {
                dirty[at] = true;
            }
        };
        for name in gone_answers {
            if answers.remove(&name) {
                changed = true;
                touch(by_callee.get(name.as_str()));
            }
        }
        for key in gone {
            if narrow.remove(&key) {
                changed = true;
                touch(by_field.get(&key));
            }
        }
        for (name, i) in gone_params {
            if let Some(c) = params.get_mut(&name).and_then(|c| c.get_mut(i))
                && std::mem::replace(c, false)
            {
                changed = true;
                touch(by_name.get(name.as_str()));
            }
        }
        if !changed {
            break;
        }
    }
    let mut out = HashSet::default();
    for (name, info) in &a.classes {
        for i in 0..info.fields.len() as u32 {
            if narrow.contains(&(roots[name].clone(), i)) {
                out.insert((name.clone(), i));
            }
        }
    }
    out
}
