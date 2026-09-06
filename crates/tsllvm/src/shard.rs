//! Splitting an emitted module into pieces that assemble at the same time.
//!
//! Nearly all of a build is clang turning one module into one object, and
//! clang's own `-ftime-report` says where: machine code generation is 61% of
//! it and instruction selection alone is 20%. That work is per function, so it
//! is the one part of a build with nothing in the way of doing it at once.
//! Measured on a twenty-file suite's module, 236 ms whole against 41 ms in
//! eight pieces.
//!
//! Every pass has run by the time this sees anything, so the split is over
//! text rather than over the program: escape analysis, the representation
//! fixpoint and devirtualisation have all had the whole module already, which
//! is what makes this different from compiling the files separately.
//!
//! **Nothing is ever copied into two pieces.** A definition lives in one and
//! the others declare it. That is the whole correctness argument, and it is
//! not a preference: `@vt.C` is compared by address, so two copies of one
//! vtable answer `instanceof` differently depending on which piece built the
//! object, and a `global` holding a program's own binding would simply be two
//! variables. Being wrong the other way, a declaration nobody defines, is a
//! link error.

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
    if n <= 1 {
        return vec![module.to_string()];
    }
    let mut preamble = String::new();
    let mut items: Vec<Item> = Vec::new();
    scan(module, &mut preamble, &mut items);
    if items.len() < n * 2 {
        return vec![module.to_string()];
    }

    // By the name rather than by size, so a body stays where it was when
    // something else in the module changes: a piece whose text is what it was
    // is a piece the object cache already has.
    for it in &mut items {
        it.chunk = (fnv(it.name) as usize) % n;
    }

    let owner: HashMap<&str, usize> =
        items.iter().map(|it| (it.name, it.chunk)).collect();
    // Which symbols are read from a piece that does not define them. Those are
    // the ones that have to be visible to the linker; the rest stay internal,
    // where the backend can still delete what nothing calls.
    let mut escaping: HashSet<&str> = HashSet::default();
    for it in &items {
        for used in symbols(it.text) {
            if owner.get(used).is_some_and(|c| *c != it.chunk) {
                escaping.insert(used);
            }
        }
    }
    for used in symbols(&preamble) {
        if owner.contains_key(used) {
            escaping.insert(used);
        }
    }

    let mut out = vec![preamble.clone(); n];
    for (k, piece) in out.iter_mut().enumerate() {
        let mut wanted: HashSet<&str> = HashSet::default();
        for it in items.iter().filter(|it| it.chunk == k) {
            piece.push_str(&promote(it.text, escaping.contains(it.name)));
            piece.push('\n');
            for used in symbols(it.text) {
                wanted.insert(used);
            }
        }
        // Everything this piece reads and another defines. Sorted, because two
        // runs of the compiler have to produce the same bytes.
        let mut names: Vec<&str> = wanted
            .iter()
            .copied()
            .filter(|u| owner.get(u).is_some_and(|c| *c != k))
            .collect();
        names.sort_unstable();
        for name in names {
            let it = items.iter().find(|it| it.name == name).expect("a named item");
            piece.push_str(&declare(it));
            piece.push('\n');
        }
    }
    out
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
        let sig = head.split_once('{').map_or(head, |(a, _)| a).trim_end();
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
