//! Splitting an emitted module into pieces that assemble at the same time.
//!
//! Nearly all of a build is clang turning one module into one object, and
//! clang's own `-ftime-report` says where: machine code generation is 61% of
//! it and instruction selection alone is 20%. That work is per function, so it
//! is the one part of a build with nothing in the way of doing it at once.
//! Measured on a twenty-file suite's module, 236 ms whole against 41 ms in
//! eight pieces.
//!
//! Escape analysis, the representation fixpoint and devirtualisation have
//! already seen the whole module. LLVM still needs small callee bodies before
//! vectorization, so other pieces can import those as `available_externally`.
//!
//! Each symbol has one emitted definition. An imported function body is only
//! optimization information; LLVM never emits it. Globals are never copied:
//! `@vt.C` is compared by address, and copying a mutable binding would create
//! independent state. References from imported bodies promote their original
//! definitions too, including dependencies originally confined to one piece.

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

/// One thing the module defines at its top level.
struct Item<'a> {
    /// The symbol, without the `@`.
    name: &'a str,
    /// The whole definition, as it appeared.
    text: &'a str,
    /// Which piece it goes in.
    chunk: usize,
    /// A function, which is declared elsewhere by its signature; a global is
    /// declared by its type.
    func: bool,
}

/// The module in `n` pieces, or one piece where there is nothing to gain.
///
/// The pieces are assembled independently and linked together, so each is
/// keyed and cached in its own right: an edit that lands in one of them leaves
/// the others alone.
pub fn split(module: &str, n: usize) -> Vec<String> {
    split_opts(module, n, true)
}

/// Like [`split`], controlling cross-shard `available_externally` imports.
///
/// Pre-link vectorization (`-O2`/`-O3`) passes `import_bodies = true`; `-O1`
/// and `-O0` builds pass `false` to avoid duplicating callee bodies across shards.
pub fn split_opts(module: &str, n: usize, import_bodies: bool) -> Vec<String> {
    // A blockaddress needs its block definition in the same LLVM module.
    if n <= 1 || module.contains("blockaddress") {
        return vec![module.to_string()];
    }
    let mut preamble = String::new();
    let mut items: Vec<Item> = Vec::new();
    scan(module, &mut preamble, &mut items);
    if items.len() < n * 2 {
        return vec![module.to_string()];
    }

    // Mega-functions (>= 768 KB) get dedicated solo shards (up to `n / 2`) so
    // instruction selection and register allocation on a single huge function
    // never share a shard with megabytes of other functions. When at least
    // three shared shards remain, functions are partitioned into three
    // contiguous locality tiers (hot user/dispatch code, warm dynamic helpers,
    // cold compiler glue) proportional to their IR byte weight so linked
    // objects cluster hot `.text` together while preserving parallel codegen
    // balance.
    const SOLO_MIN_BYTES: usize = 768 * 1024;
    let mut solo: Vec<usize> = Vec::new();
    let mut heavy: Vec<usize> = Vec::new();
    let mut light: Vec<usize> = Vec::new();
    for (idx, it) in items.iter().enumerate() {
        if it.func && it.text.len() >= SOLO_MIN_BYTES {
            solo.push(idx);
        } else if it.func && it.text.len() > 32 * 1024 {
            heavy.push(idx);
        } else {
            light.push(idx);
        }
    }
    solo.sort_unstable_by(|&a, &b| {
        items[b].text.len().cmp(&items[a].text.len()).then_with(|| items[a].name.cmp(items[b].name))
    });
    let max_solo = (n / 2).min(solo.len());
    let shared_start = max_solo;
    let shared_n = n - shared_start;
    let mut chunk_bytes = vec![0usize; n];
    for (c, &idx) in solo.iter().take(max_solo).enumerate() {
        items[idx].chunk = c;
        chunk_bytes[c] = items[idx].text.len();
    }
    // Any overflow mega-functions beyond `max_solo` join `heavy`.
    heavy.extend(solo.into_iter().skip(max_solo));
    if shared_n >= 3 {
        let mut light_funcs: Vec<usize> = Vec::new();
        let mut light_globals: Vec<usize> = Vec::new();
        for idx in light {
            if items[idx].func {
                light_funcs.push(idx);
            } else {
                light_globals.push(idx);
            }
        }
        let mut tier_bytes = [0usize; 3];
        let mut tier_counts = [0usize; 3];
        for &idx in heavy.iter().chain(light_funcs.iter()) {
            let tier = func_tier(items[idx].name, items[idx].text.len());
            tier_bytes[tier] += items[idx].text.len();
            tier_counts[tier] += 1;
        }
        let tier_ranges = partition_tier_shards(shared_start, shared_n, tier_bytes, tier_counts);
        if !heavy.is_empty() {
            heavy.sort_unstable_by(|&a, &b| {
                items[b]
                    .text
                    .len()
                    .cmp(&items[a].text.len())
                    .then_with(|| items[a].name.cmp(items[b].name))
            });
            for idx in heavy {
                let tier = func_tier(items[idx].name, items[idx].text.len());
                let range = &tier_ranges[tier];
                let target = (range.start..range.end)
                    .min_by_key(|&c| chunk_bytes[c])
                    .unwrap_or(shared_start);
                items[idx].chunk = target;
                chunk_bytes[target] += items[idx].text.len();
            }
        }
        let tier_avg = [
            tier_bytes[0].div_ceil(tier_ranges[0].len().max(1)),
            tier_bytes[1].div_ceil(tier_ranges[1].len().max(1)),
            tier_bytes[2].div_ceil(tier_ranges[2].len().max(1)),
        ];
        for idx in light_funcs {
            let tier = func_tier(items[idx].name, items[idx].text.len());
            let range = &tier_ranges[tier];
            let width = range.len().max(1);
            let pref = range.start + ((fnv(items[idx].name) as usize) % width);
            let target = if chunk_bytes[pref] < tier_avg[tier] {
                pref
            } else {
                (range.start..range.end)
                    .min_by_key(|&c| chunk_bytes[c])
                    .unwrap_or(pref)
            };
            items[idx].chunk = target;
            chunk_bytes[target] += items[idx].text.len();
        }
        let shared_total: usize = light_globals.iter().map(|&i| items[i].text.len()).sum::<usize>()
            + chunk_bytes[shared_start..].iter().sum::<usize>();
        let avg_bytes = shared_total.div_ceil(shared_n.max(1));
        for idx in light_globals {
            let pref = shared_start + ((fnv(items[idx].name) as usize) % shared_n.max(1));
            let target = if chunk_bytes[pref] < avg_bytes {
                pref
            } else {
                (shared_start..n)
                    .min_by_key(|&c| chunk_bytes[c])
                    .unwrap_or(pref)
            };
            items[idx].chunk = target;
            chunk_bytes[target] += items[idx].text.len();
        }
    } else {
        let balance_light = max_solo > 0 || !heavy.is_empty();
        if !heavy.is_empty() {
            heavy.sort_unstable_by(|&a, &b| {
                items[b]
                    .text
                    .len()
                    .cmp(&items[a].text.len())
                    .then_with(|| items[a].name.cmp(items[b].name))
            });
            for idx in heavy {
                let target = (shared_start..n)
                    .min_by_key(|&c| chunk_bytes[c])
                    .unwrap_or(shared_start);
                items[idx].chunk = target;
                chunk_bytes[target] += items[idx].text.len();
            }
        }
        let shared_total: usize = light.iter().map(|&i| items[i].text.len()).sum::<usize>()
            + chunk_bytes[shared_start..].iter().sum::<usize>();
        let avg_bytes = shared_total.div_ceil(shared_n.max(1));
        for idx in light {
            let pref = shared_start + ((fnv(items[idx].name) as usize) % shared_n.max(1));
            let target = if !balance_light || chunk_bytes[pref] < avg_bytes {
                pref
            } else {
                (shared_start..n)
                    .min_by_key(|&c| chunk_bytes[c])
                    .unwrap_or(pref)
            };
            items[idx].chunk = target;
            chunk_bytes[target] += items[idx].text.len();
        }
    }
    // An alias must name a definition in its own module, never a declaration.
    let homes: HashMap<_, _> = items.iter().map(|item| (item.name, item.chunk)).collect();
    for it in &mut items {
        if !it.func
            && let Some((_, aliased)) = it.text.split_once(" alias ")
            && let Some(home) = symbols(aliased).find_map(|name| homes.get(name))
        {
            it.chunk = *home;
        }
    }

    let indices: HashMap<_, _> = items.iter().enumerate().map(|(index, item)| (item.name, index)).collect();
    let attrs = parse_attr_groups(&preamble);
    let preamble_syms: Vec<usize> = symbols(&preamble)
        .filter_map(|name| indices.get(name).copied())
        .collect();

    let threads = if items.len() >= 256 {
        let cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
        (items.len() / 128).min(cores).clamp(1, 16)
    } else {
        1
    };

    type ScanPart = (Vec<Vec<usize>>, Vec<Option<ImportCost>>);
    let (references, costs): ScanPart = if threads <= 1 {
        let references = items
            .iter()
            .map(|item| item_refs(item.text, &indices))
            .collect();
        let costs = if import_bodies {
            items.iter().map(|item| import_cost(item, &attrs)).collect()
        } else {
            std::iter::repeat_with(|| None).take(items.len()).collect()
        };
        (references, costs)
    } else {
        let chunk_len = items.len().div_ceil(threads);
        let items_ref = &items;
        let indices_ref = &indices;
        let attrs_ref = &attrs;
        let parts: Vec<ScanPart> = std::thread::scope(|s| {
            let handles: Vec<_> = items_ref
                .chunks(chunk_len)
                .map(|slice| {
                    s.spawn(move || {
                        let mut refs = Vec::with_capacity(slice.len());
                        let mut cs = Vec::with_capacity(slice.len());
                        for item in slice {
                            refs.push(item_refs(item.text, indices_ref));
                            cs.push(if import_bodies { import_cost(item, attrs_ref) } else { None });
                        }
                        (refs, cs)
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().expect("shard scan worker panicked")).collect()
        });
        let mut references = Vec::with_capacity(items.len());
        let mut costs = Vec::with_capacity(items.len());
        for (r, c) in parts {
            references.extend(r);
            costs.extend(c);
        }
        (references, costs)
    };

    let plans: Vec<Imports> = if threads <= 1 {
        (0..n).map(|chunk| imports(chunk, &items, &references, &costs, &preamble_syms)).collect()
    } else {
        let items_ref = &items;
        let refs_ref = &references;
        let costs_ref = &costs;
        let pre_ref = &preamble_syms;
        std::thread::scope(|s| {
            let handles: Vec<_> = (0..n)
                .map(|chunk| s.spawn(move || imports(chunk, items_ref, refs_ref, costs_ref, pre_ref)))
                .collect();
            handles.into_iter().map(|h| h.join().expect("shard import worker panicked")).collect()
        })
    };

    // Which symbols are read from a piece that does not define them. Those are
    // the ones that have to be visible to the linker; the rest stay internal,
    // where the backend can still delete what nothing calls.
    let mut escaping: HashSet<&str> = HashSet::default();
    for plan in &plans {
        for &index in &plan.wanted { escaping.insert(items[index].name); }
    }

    let per_chunk = preamble.len() + module.len() / n + 4096;
    let build_piece = |k: usize| -> String {
        let mut piece = String::with_capacity(per_chunk);
        piece.push_str(&preamble);
        for it in items.iter().filter(|it| it.chunk == k) {
            piece.push_str(&promote(it.text, escaping.contains(it.name)));
            piece.push('\n');
        }
        // Everything this piece reads and another defines. Sorted, because two
        // runs of the compiler have to produce the same bytes.
        let mut names: Vec<_> = plans[k].wanted.iter().copied().collect();
        names.sort_unstable_by_key(|&index| items[index].name);
        for index in names {
            let it = &items[index];
            if plans[k].bodies.contains(&index) {
                let text = promote(it.text, true);
                let signature = text.strip_prefix("define ").expect("function definition");
                piece.push_str("define available_externally ");
                piece.push_str(signature.strip_prefix("external ").unwrap_or(signature));
            } else {
                piece.push_str(&declare(it));
            }
            piece.push('\n');
        }
        piece
    };

    if threads <= 1 {
        (0..n).map(build_piece).collect()
    } else {
        std::thread::scope(|s| {
            let handles: Vec<_> = (0..n)
                .map(|k| {
                    let f = &build_piece;
                    s.spawn(move || f(k))
                })
                .collect();
            handles.into_iter().map(|h| h.join().expect("shard build worker panicked")).collect()
        })
    }
}

fn item_refs(text: &str, indices: &HashMap<&str, usize>) -> Vec<usize> {
    let mut refs: Vec<_> = symbols(text).filter_map(|name| indices.get(name).copied()).collect();
    refs.sort_unstable();
    refs.dedup();
    refs
}

struct AttrGroups<'a> {
    noinline: HashSet<&'a str>,
    optnone: HashSet<&'a str>,
    alwaysinline: HashSet<&'a str>,
}

fn parse_attr_groups(preamble: &str) -> AttrGroups<'_> {
    let mut out = AttrGroups {
        noinline: HashSet::default(),
        optnone: HashSet::default(),
        alwaysinline: HashSet::default(),
    };
    for line in preamble.lines() {
        let Some(rest) = line.strip_prefix("attributes ") else { continue };
        let Some((id, body)) = rest.split_once(" = ") else { continue };
        for attr in body.split_whitespace() {
            match attr {
                "noinline" => { out.noinline.insert(id); }
                "optnone" => { out.optnone.insert(id); }
                "alwaysinline" => { out.alwaysinline.insert(id); }
                _ => {}
            }
        }
    }
    out
}

struct Imports {
    wanted: HashSet<usize>,
    bodies: HashSet<usize>,
}

struct ImportCost {
    instructions: usize,
    always: bool,
}

const FUNCTION_IMPORT_BYTES: usize = 16 * 1024;

fn import_cost(item: &Item, attrs: &AttrGroups<'_>) -> Option<ImportCost> {
    if !item.func { return None; }
    let head = item.text.lines().next()?;
    let mut always = false;
    for word in head.split_whitespace() {
        if word == "noinline"
            || word == "optnone"
            || matches!(
                word,
                "available_externally"
                    | "linkonce"
                    | "weak"
                    | "common"
                    | "appending"
                    | "extern_weak"
                    | "linkonce_odr"
                    | "weak_odr"
                    | "dllimport"
                    | "dllexport"
                    | "prefix"
                    | "prologue"
            )
            || word.starts_with("comdat")
            || (word.starts_with('#') && (attrs.noinline.contains(word) || attrs.optnone.contains(word)))
        {
            return None;
        }
        if word == "alwaysinline" || (word.starts_with('#') && attrs.alwaysinline.contains(word)) {
            always = true;
        }
    }
    if (!always && item.text.len() > FUNCTION_IMPORT_BYTES) || item.text.contains("indirectbr ") {
        return None;
    }
    let mut slots = HashSet::default();
    for line in item.text.lines() {
        if let Some((slot, rhs)) = line.trim().split_once(" = ")
            && rhs.starts_with("alloca ")
        { slots.insert(slot); }
    }
    // ThinLTO's import limit is 100 optimized instructions, with a 0.7
    // transitive discount (LLVM FunctionImport.cpp). Our IR precedes mem2reg
    // and cast folding, so their scaffolding does not consume that estimate.
    // Byte caps below bound underestimates; LLVM still decides what to inline.
    let instructions = item.text.lines().skip(1).filter(|line| {
        let line = line.trim();
        if line.is_empty() || line.starts_with(';') || line.ends_with(':') || line == "}" { return false; }
        let rhs = line.split_once(" = ").map_or(line, |(_, rhs)| rhs);
        let op = rhs.split_whitespace().next().unwrap_or("");
        if matches!(op, "alloca" | "sext" | "zext" | "trunc") { return false; }
        if matches!(op, "load" | "store") && !rhs.contains("volatile") && !rhs.contains("atomic")
            && let Some((_, address)) = rhs.split_once(", ptr ")
            && slots.contains(address.split([',', ' ']).next().unwrap_or(""))
        { return false; }
        true
    }).count();
    Some(ImportCost { instructions, always })
}

fn imports(chunk: usize, items: &[Item], references: &[Vec<usize>], costs: &[Option<ImportCost>], preamble_syms: &[usize]) -> Imports {
    const INSTRUCTIONS: usize = 100;
    const SHARD_BYTES: usize = 256 * 1024;
    let mut result = Imports { wanted: HashSet::default(), bodies: HashSet::default() };
    let mut work = std::collections::VecDeque::new();
    for (index, item) in items.iter().enumerate() {
        if item.chunk == chunk { work.extend(references[index].iter().map(|&index| (index, INSTRUCTIONS))); }
    }
    work.extend(preamble_syms.iter().map(|&index| (index, INSTRUCTIONS)));
    let mut seen = vec![None; items.len()];
    let mut bytes = 0;
    while let Some((index, threshold)) = work.pop_front() {
        let item = &items[index];
        if item.chunk == chunk { continue; }
        result.wanted.insert(index);
        if seen[index].is_some_and(|previous| previous >= threshold) { continue; }
        seen[index] = Some(threshold);
        let Some(cost) = &costs[index] else { continue; };
        if !cost.always && (cost.instructions > threshold || item.text.len() > FUNCTION_IMPORT_BYTES
            || !result.bodies.contains(&index) && bytes + item.text.len() > SHARD_BYTES)
        { continue; }
        if result.bodies.insert(index) { bytes += item.text.len(); }
        work.extend(references[index].iter().map(|&index| (index, threshold * 7 / 10)));
    }
    result
}

/// The module's top level, as the things it defines and everything else.
///
/// Everything else is the type definitions, the attribute groups and the
/// `declare` lines, all of which every piece needs and none of which defines
/// anything, so they are repeated rather than divided.
fn scan<'a>(module: &'a str, preamble: &mut String, items: &mut Vec<Item<'a>>) {
    let bytes = module.as_bytes();
    let mut at = 0;
    while at < module.len() {
        let end = module[at..].find('\n').map_or(module.len(), |i| at + i + 1);
        let line = &module[at..end];
        if line.starts_with("define ") {
            // To the closing brace at column zero, which is where the emitter
            // puts it and nowhere else.
            let mut stop = end;
            while stop < module.len() {
                let e = module[stop..].find('\n').map_or(module.len(), |i| stop + i + 1);
                let l = &module[stop..e];
                stop = e;
                if l.starts_with('}') {
                    break;
                }
            }
            if let Some(name) = symbol_of(line) {
                items.push(Item { name, text: &module[at..stop], chunk: 0, func: true });
            } else {
                preamble.push_str(&module[at..stop]);
            }
            at = stop;
            continue;
        }
        // A global definition is one line: `@name = <linkage...> <type> <init>`.
        // A declaration of one, which says `external`, defines nothing and
        // belongs with the rest of the preamble.
        let global = bytes[at] == b'@' && line.contains(" = ") && !line.contains(" external ");
        if global
            && let Some(name) = symbol_of(line)
        {
            items.push(Item { name, text: line, chunk: 0, func: false });
            at = end;
            continue;
        }
        preamble.push_str(line);
        at = end;
    }
}

/// The symbol a definition names, without the `@`.
fn symbol_of(line: &str) -> Option<&str> {
    let at = line.find('@')? + 1;
    let rest = &line[at..];
    let n = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '$'))?;
    (n > 0).then(|| &rest[..n])
}

/// Every `@symbol` a piece of text reads.
fn symbols(text: &str) -> impl Iterator<Item = &str> {
    text.match_indices('@').filter_map(|(i, _)| {
        let rest = &text[i + 1..];
        let n = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '$'))
            .unwrap_or(rest.len());
        (n > 0).then(|| &rest[..n])
    })
}

/// A definition with its linkage raised where another piece reads it.
///
/// `private` and `internal` mean "this file", and the file is now several. A
/// symbol nothing else reads keeps what it had, so the backend can still see
/// that nothing calls it.
fn promote(text: &str, escapes: bool) -> String {
    if !escapes {
        return text.to_string();
    }
    for (from, to) in [
        ("define internal ", "define "),
        ("define private ", "define "),
        (" = private unnamed_addr ", " = unnamed_addr "),
        (" = internal unnamed_addr ", " = unnamed_addr "),
        (" = private ", " = "),
        (" = internal ", " = "),
    ] {
        if let Some(i) = text.find(from) {
            // The first occurrence only, and only in the first line: a body
            // may say `internal` about something else entirely.
            if text[..i].contains('\n') {
                continue;
            }
            return format!("{}{to}{}", &text[..i], &text[i + from.len()..]);
        }
    }
    text.to_string()
}

/// What another piece writes in place of a definition it does not own.
fn declare(it: &Item) -> String {
    if it.func {
        let head = it.text.split('\n').next().unwrap_or("");
        let sig = head.rsplit_once('{').map_or(head, |(a, _)| a).trim_end();
        let sig = sig.split(" personality ").next().unwrap_or(sig).trim_end();
        let sig = sig
            .replacen("define internal ", "declare ", 1)
            .replacen("define private ", "declare ", 1)
            .replacen("define ", "declare ", 1);
        // A declaration carries no parameter names and no body attributes, but
        // LLVM accepts both, so the signature goes over as it stands.
        return sig;
    }
    // `@x = <linkage> <attrs> <type> <initialiser>` becomes
    // `@x = external <global|constant> <type>`.
    let (head, rest) = it.text.split_once(" = ").unwrap_or((it.text, ""));
    // An alias, `@x = <linkage> alias <type>, <aliasee>`, is declared as a
    // global of the type it names: a vtable named past the walk in front of it.
    if let Some((_, aliased)) = rest.split_once(" alias ") {
        let ty = aliased.split_once(", ").map_or(aliased, |(t, _)| t);
        return format!("{head} = external constant {ty}");
    }
    let kind = if rest.contains(" constant ") || rest.starts_with("constant ") {
        "constant"
    } else {
        "global"
    };
    let (attrs, after) = rest.split_once(kind).unwrap_or(("", ""));
    let after = after.trim_start();
    let ty = type_of(after);
    // TLS is part of the symbol's ABI, including its access model. Dropping
    // it makes another shard emit a non-TLS reference to a TLS definition.
    let tls = attrs.split_whitespace().find(|attr| attr.starts_with("thread_local"));
    match tls {
        Some(tls) => format!("{head} = external {tls} {kind} {ty}"),
        None => format!("{head} = external {kind} {ty}"),
    }
}

/// The type at the head of an initialiser, which is everything up to the value.
///
/// A type is balanced in `[`, `{` and `<`, so the end of one is where those
/// close and a space follows. `[8 x i8]`, `%TsString` and
/// `{ [8 x i8], %TsString }` are the three shapes the emitter writes.
fn type_of(s: &str) -> &str {
    let b = s.as_bytes();
    let mut depth = 0i32;
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'[' | b'{' | b'<' => depth += 1,
            b']' | b'}' | b'>' => depth -= 1,
            b' ' if depth == 0 && i > 0 => return &s[..i],
            _ => {}
        }
        i += 1;
        if depth == 0 && i < b.len() && b[i] == b' ' && matches!(b[i - 1], b']' | b'}' | b'>') {
            return &s[..i];
        }
    }
    s
}

/// Classifies a function symbol into a locality tier (0 = hot, 1 = warm, 2 = cold).
fn func_tier(name: &str, text_len: usize) -> usize {
    if (name.starts_with("ts.init.")
        && name != "ts.init.file.0"
        && !name.starts_with("ts.init.file.0."))
        || (name.starts_with("ts.fnadapt.") && !name.contains(".spec.") && text_len > 2048)
        || name.starts_with("ts.crel.")
        || name.starts_with("ts.trace.")
        || name.starts_with("ts.clone.")
        || name.starts_with("ts.iface.desc.")
        || (name.starts_with("ts.view.") && name.ends_with(".slow"))
        || (name.starts_with("ts.drop.")
            && name != "ts.drop.Unknown"
            && !name.starts_with("ts.drop.Unknown.")
            && !name.starts_with("ts.drop.C."))
    {
        2
    } else if (name.starts_with("ts.fnadapt.") && !name.contains(".spec."))
        || name.starts_with("ts.unknown.layout.")
        || name.starts_with("ts.property.")
        || name.starts_with("ts.any.")
        || name.starts_with("ts.fn.to_erased.")
        || name.starts_with("ts.dynamic.")
        || name.starts_with("ts.described.")
        || name.starts_with("ts.unbox.fn.")
    {
        1
    } else {
        0
    }
}

/// Partitions `shared_n` shards starting at `shared_start` into three contiguous
/// ranges for Tier 0, Tier 1, and Tier 2 proportional to each tier's byte weight.
fn partition_tier_shards(
    shared_start: usize,
    shared_n: usize,
    tier_bytes: [usize; 3],
    tier_counts: [usize; 3],
) -> [std::ops::Range<usize>; 3] {
    let mut k = [0usize; 3];
    let mut rem = shared_n;
    for (kt, &count) in k.iter_mut().zip(&tier_counts) {
        if count > 0 && rem > 0 {
            *kt = 1;
            rem -= 1;
        }
    }
    while rem > 0 {
        // Assign each extra shard to the active tier with the highest average
        // bytes per shard that still has more functions than shards.
        let mut best: Option<usize> = None;
        for (t, &kt) in k.iter().enumerate() {
            if kt == 0 || kt >= tier_counts[t] {
                continue;
            }
            best = match best {
                None => Some(t),
                Some(b) => {
                    let lhs = (tier_bytes[t] as u128) * (k[b] as u128);
                    let rhs = (tier_bytes[b] as u128) * (kt as u128);
                    if lhs > rhs { Some(t) } else { Some(b) }
                }
            };
        }
        if let Some(t) = best {
            k[t] += 1;
            rem -= 1;
        } else {
            let fallback = k.iter().rposition(|&kt| kt > 0).unwrap_or(0);
            k[fallback] += rem;
            rem = 0;
        }
    }
    let s0 = shared_start;
    let s1 = s0 + k[0];
    let s2 = s1 + k[1];
    let s3 = s2 + k[2];
    debug_assert_eq!(s3, shared_start + shared_n);
    [s0..s1, s1..s2, s2..s3]
}

/// FNV-1a, which needs a name and not a guarantee: what it decides is which
/// piece a body lands in, and every piece is compiled the same way.
fn fnv(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aggregate_function_signatures_survive_sharding() {
        let text = "define private { i128, i64 } @Salama({ i64, i64 } %n) alwaysinline nounwind memory(none) {\nentry:\n  ret { i128, i64 } zeroinitializer\n}\n";
        let item = Item { name: "Salama", text, chunk: 0, func: true };
        assert_eq!(declare(&item), "declare { i128, i64 } @Salama({ i64, i64 } %n) alwaysinline nounwind memory(none)");
    }

    fn name(label: &str, chunk: usize) -> String {
        (0..).map(|index| format!("Salama_{label}_{index}"))
            .find(|name| fnv(name) as usize % 2 == chunk).unwrap()
    }

    fn function(name: &str, attributes: &str, instructions: &str) -> String {
        format!("define internal i64 @{name}() {attributes} {{\nentry:\n{instructions}  ret i64 0\n}}\n")
    }

    #[test]
    fn imports_transitive_bodies_and_promotes_their_private_dependencies() {
        let caller = name("caller", 0);
        let helper = name("helper", 1);
        let leaf = name("leaf", 1);
        let state = name("state", 1);
        let identity = name("identity", 1);
        let text = format!("@{state} = internal global i64 3\n@{identity} = private constant ptr @{leaf}\n{}{}{}",
            function(&caller, "", &format!("  %value = call i64 @{helper}()\n")),
            function(&helper, "", &format!("  %value = call i64 @{leaf}()\n  %identity = load ptr, ptr @{identity}\n  %same = icmp eq ptr %identity, @{leaf}\n")),
            function(&leaf, "", &format!("  %value = load i64, ptr @{state}\n")));
        let pieces = split(&text, 2);
        assert_eq!(pieces.len(), 2);
        for callee in [&helper, &leaf] {
            assert!(pieces[0].contains(&format!("define available_externally i64 @{callee}()")));
            assert!(pieces[1].contains(&format!("define i64 @{callee}()")));
            assert_eq!(pieces.iter().map(|piece| piece.matches(&format!("define i64 @{callee}()")).count()).sum::<usize>(), 1);
            assert!(!pieces[0].contains(&format!("declare i64 @{callee}()")));
        }
        assert!(pieces[0].contains(&format!("@{state} = external global i64")));
        assert!(pieces[0].contains(&format!("@{identity} = external constant ptr")));
        assert!(pieces[1].contains(&format!("@{state} = global i64 3")));
        assert!(pieces[1].contains(&format!("@{identity} = constant ptr @{leaf}")));
        assert!(!pieces[0].contains(&format!("@{identity} = constant ptr")));
        assert_eq!(pieces, split(&text, 2));
    }

    #[test]
    fn an_alias_lives_beside_its_aliasee_and_is_declared_by_its_type() {
        let table = name("table", 0);
        let alias = name("alias", 1);
        let reader = name("reader", 1);
        let text = format!("@{table} = internal unnamed_addr constant {{ ptr, [1 x ptr] }} zeroinitializer, align 8\n\
            @{alias} = internal unnamed_addr alias [1 x ptr], getelementptr inbounds ({{ ptr, [1 x ptr] }}, ptr @{table}, i32 0, i32 1)\n{}{}",
            function(&reader, "", &format!("  %slot = load ptr, ptr @{alias}\n")),
            function(&name("filler", 0), "", ""));
        let pieces = split(&text, 2);
        assert_eq!(pieces.len(), 2);
        assert!(pieces[0].contains(&format!("@{alias} = unnamed_addr alias [1 x ptr]")));
        assert!(pieces[1].contains(&format!("@{alias} = external constant [1 x ptr]")));
        assert!(!pieces[1].contains(&format!("@{table} =")));
    }

    #[test]
    fn imports_are_bounded_and_alwaysinline_attributes_are_header_only() {
        let caller = name("caller", 0);
        let helper = name("helper", 1);
        let leaf = name("leaf", 1);
        let dependency = name("dependency", 1);
        let ops = (0..80).map(|index| format!("  %v{index} = add i64 1, 2\n")).collect::<String>();
        let text = format!("{}{}{}{}",
            function(&caller, "", &format!("  %value = call i64 @{helper}()\n")),
            function(&helper, "", &format!("  %value = call i64 @{leaf}()\n")),
            function(&leaf, "", &format!("{ops}  %value = call i64 @{dependency}()\n")),
            function(&dependency, "", ""));
        let pieces = split(&text, 2);
        assert!(pieces[0].contains(&format!("define available_externally i64 @{helper}()")));
        assert!(pieces[0].contains(&format!("declare i64 @{leaf}()")));
        assert!(!pieces[0].contains(&format!("@{dependency}")));

        let large = (0..800).map(|index| format!("  %v{index} = add i64 1, 2\n")).collect::<String>();
        let text = format!("{}{}{}{}attributes #7 = {{ alwaysinline nounwind }}\n",
            function(&caller, "", &format!("  %value = call i64 @{helper}()\n")),
            function(&helper, "#7", &format!("{large}  %value = call i64 @{leaf}()\n")),
            function(&leaf, "noinline", &format!("  %value = call i64 @{dependency}()\n")),
            function(&dependency, "", ""));
        let pieces = split(&text, 2);
        assert!(pieces[0].contains(&format!("define available_externally i64 @{helper}() #7")));
        assert!(pieces[0].contains(&format!("declare i64 @{leaf}() noinline")));
        assert!(!pieces[0].contains(&format!("@{dependency}")));

        let text = function("Salama", "", "  ; alwaysinline\n");
        let item = Item { name: "Salama", text: &text, chunk: 0, func: true };
        let empty = parse_attr_groups("");
        assert!(!import_cost(&item, &empty).unwrap().always);
    }

    #[test]
    fn rejects_unsupported_imports_and_keeps_block_addresses_together() {
        let noinline_attrs = parse_attr_groups("attributes #4 = { noinline }\n");
        for attributes in ["noinline", "optnone", "comdat($Salama)", "#4"] {
            let text = function("Salama", attributes, "");
            let item = Item { name: "Salama", text: &text, chunk: 0, func: true };
            assert!(import_cost(&item, &noinline_attrs).is_none());
        }
        let empty = parse_attr_groups("");
        for linkage in ["weak", "linkonce", "linkonce_odr", "available_externally"] {
            let text = function("Salama", "", "").replacen("internal", linkage, 1);
            let item = Item { name: "Salama", text: &text, chunk: 0, func: true };
            assert!(import_cost(&item, &empty).is_none());
        }
        let text = "@Salama_block = internal global ptr blockaddress(@Salama, %entry)\ndefine internal void @Salama() {\nentry:\n  ret void\n}\n";
        assert_eq!(split(text, 2), vec![text]);
    }

    #[test]
    fn cast_and_stack_scaffolding_do_not_hide_small_callees() {
        use std::fmt::Write;
        let mut instructions = String::new();
        for index in 0..100 {
            writeln!(instructions, "  %slot{index} = alloca i64\n  store i64 1, ptr %slot{index}\n  %v{index} = load i64, ptr %slot{index}\n  %n{index} = trunc i64 %v{index} to i32\n  %w{index} = zext i32 %n{index} to i64").unwrap();
        }
        instructions.push_str("  %result = add i64 %w0, %w1\n");
        let text = function("Salama", "", &instructions);
        let item = Item { name: "Salama", text: &text, chunk: 0, func: true };
        let empty = parse_attr_groups("");
        assert_eq!(import_cost(&item, &empty).unwrap().instructions, 2);
    }

    #[test]
    fn hot_warm_cold_tiers_separate_into_disjoint_shard_ranges() {
        use std::fmt::Write;

        assert_eq!(func_tier("lambda.loop$0", 512), 0);
        assert_eq!(func_tier("vt.m.12", 512), 0);
        assert_eq!(func_tier("ts.drop.Unknown", 512), 0);
        assert_eq!(func_tier("ts.drop.C.ExitPrimitive$0", 512), 0);
        assert_eq!(func_tier("ts.view.foo.fast", 512), 0);
        assert_eq!(func_tier("ts.fnadapt.3.spec.0", 512), 0);
        assert_eq!(func_tier("ts.fnadapt.3.spec.0", 4096), 0);
        assert_eq!(func_tier("ts.fnadapt.3", 512), 1);
        assert_eq!(func_tier("ts.fnadapt.3", 2048), 1);
        assert_eq!(func_tier("ts.property.get", 512), 1);
        assert_eq!(func_tier("ts.unknown.layout.0", 512), 1);
        assert_eq!(func_tier("ts.init.main", 512), 2);
        assert_eq!(func_tier("ts.fnadapt.3", 2049), 2);
        assert_eq!(func_tier("ts.trace.Obj$0", 512), 2);
        assert_eq!(func_tier("ts.view.foo.slow", 512), 2);
        assert_eq!(func_tier("ts.drop.Obj$0", 512), 2);

        let mut text = String::new();
        let mut hot_names: Vec<String> = Vec::new();
        let mut warm_names: Vec<String> = Vec::new();
        let mut cold_names: Vec<String> = Vec::new();

        text.push_str(
            "@tbl = internal unnamed_addr constant { ptr, [1 x ptr] } zeroinitializer, align 8\n\
             @tbl_alias = internal unnamed_addr alias [1 x ptr], getelementptr inbounds ({ ptr, [1 x ptr] }, ptr @tbl, i32 0, i32 1)\n",
        );

        let pad = "  %p = add i64 1, 2\n".repeat(10);
        for i in 0..8 {
            let n = format!("lambda.hot_{i}");
            text.push_str(&function(&n, "", &pad));
            hot_names.push(n);
        }
        for i in 0..4 {
            let n = format!("vt.m.{i}");
            text.push_str(&function(&n, "", &pad));
            hot_names.push(n);
        }
        for extra in [
            "ts.drop.Unknown",
            "ts.drop.C.ExitPrimitive$0",
            "ts.fnadapt.99.spec.0",
            "ts.Foo.bar",
            "main",
        ] {
            let body = if extra == "main" {
                "  %slot = load ptr, ptr @tbl_alias\n"
            } else {
                &pad
            };
            text.push_str(&function(extra, "", body));
            hot_names.push(extra.to_string());
        }

        let mut heavy_body = String::new();
        for i in 0..1600 {
            writeln!(heavy_body, "  %h{i} = add i64 1, 2").unwrap();
        }
        assert!(heavy_body.len() > 32 * 1024);
        text.push_str(&function("lambda.heavy_hot", "", &heavy_body));
        hot_names.push("lambda.heavy_hot".to_string());

        for i in 0..4 {
            let n = format!("ts.unknown.layout.{i}");
            text.push_str(&function(&n, "", &pad));
            warm_names.push(n);
        }
        for extra in [
            "ts.property.get",
            "ts.any.call",
            "ts.fn.to_erased.0",
            "ts.dynamic.get",
            "ts.described.get",
            "ts.unbox.fn.0",
        ] {
            text.push_str(&function(extra, "", &pad));
            warm_names.push(extra.to_string());
        }

        for i in 0..6 {
            let n = format!("ts.init.{i}");
            text.push_str(&function(&n, "", &pad));
            cold_names.push(n);
        }
        for i in 0..6 {
            let n = format!("ts.fnadapt.{i}");
            text.push_str(&function(&n, "", &pad));
            warm_names.push(n);
        }
        for i in 0..4 {
            let n = format!("ts.trace.{i}");
            text.push_str(&function(&n, "", &pad));
            cold_names.push(n);
        }
        for extra in [
            "ts.crel.0",
            "ts.clone.0",
            "ts.iface.desc.0",
            "ts.view.foo.slow",
            "ts.drop.Obj$0",
        ] {
            text.push_str(&function(extra, "", &pad));
            cold_names.push(extra.to_string());
        }
        text.push_str(&function("ts.fnadapt.heavy_cold", "", &heavy_body));
        cold_names.push("ts.fnadapt.heavy_cold".to_string());

        let pieces = split(&text, 6);
        assert_eq!(pieces.len(), 6);
        assert_eq!(pieces, split(&text, 6));

        let owner_of = |sym: &str| -> usize {
            let needle = format!("@{sym}(");
            let owners: Vec<usize> = pieces
                .iter()
                .enumerate()
                .filter_map(|(i, p)| {
                    p.lines()
                        .any(|line| {
                            line.starts_with("define ")
                                && !line.starts_with("define available_externally ")
                                && line.contains(&needle)
                        })
                        .then_some(i)
                })
                .collect();
            assert_eq!(owners.len(), 1, "symbol {sym} should be defined in exactly one shard");
            owners[0]
        };

        let hot_chunks: Vec<usize> = hot_names.iter().map(|n| owner_of(n)).collect();
        let warm_chunks: Vec<usize> = warm_names.iter().map(|n| owner_of(n)).collect();
        let cold_chunks: Vec<usize> = cold_names.iter().map(|n| owner_of(n)).collect();

        let hot_max = *hot_chunks.iter().max().unwrap();
        let warm_min = *warm_chunks.iter().min().unwrap();
        let warm_max = *warm_chunks.iter().max().unwrap();
        let cold_min = *cold_chunks.iter().min().unwrap();

        assert!(
            hot_max < warm_min && warm_max < cold_min,
            "tiers must occupy disjoint ascending shard ranges: hot_max={hot_max}, warm={warm_min}..={warm_max}, cold_min={cold_min}"
        );

        let tbl_owner = pieces
            .iter()
            .position(|p| p.contains("@tbl = ") && !p.contains("@tbl = external"))
            .unwrap();
        let alias_owner = pieces
            .iter()
            .position(|p| p.contains("@tbl_alias = ") && p.contains(" alias "))
            .unwrap();
        assert_eq!(tbl_owner, alias_owner);

        let mut balanced = String::new();
        for i in 0..24 {
            balanced.push_str(&function(&format!("lambda.b_{i}"), "", &pad));
            balanced.push_str(&function(&format!("ts.property.b_{i}"), "", &pad));
            balanced.push_str(&function(&format!("ts.init.b_{i}"), "", &pad));
        }
        let bpieces = split(&balanced, 6);
        assert_eq!(bpieces.len(), 6);
        let min_len = bpieces.iter().map(String::len).min().unwrap();
        let max_len = bpieces.iter().map(String::len).max().unwrap();
        assert!(
            max_len <= min_len * 2,
            "balanced workload shards should stay within 2x size: min={min_len}, max={max_len}"
        );
    }
}
