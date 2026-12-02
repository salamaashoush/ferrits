//! The pinned `webgpu.idl`, read as declarations rather than as text.
//!
//! A member is a statement and not a line: `copyBufferToBuffer` spans six of
//! them, and a parser that reads lines counts its argument names as members
//! and its name as none. So the source is split into declarations by brace,
//! and a declaration's body into members by the semicolons its own nesting
//! does not swallow.
//!
//! What this is for is [`Idl::probe`], which writes the TypeScript that names
//! every member the standard declares. The compiler checking that file is the
//! check: a member missing from the package, an enumeration value the package
//! does not carry, an operation declared as a property, each is a diagnostic
//! naming it rather than a substring that happened not to be found.

use std::collections::BTreeSet;
use std::fmt::Write as _;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Interface,
    Mixin,
    Dictionary,
    Namespace,
    Enum,
}

#[derive(Clone)]
pub enum Member {
    /// `readonly attribute GPUSupportedFeatures features;`
    Attribute(String),
    /// `GPUBuffer createBuffer(GPUBufferDescriptor descriptor);`
    Operation(String),
    /// `static DOMPoint fromPoint(optional DOMPointInit other = {});`, which
    /// is on the constructor rather than on an instance.
    Static(String),
    /// `const GPUFlagsConstant STORAGE = 0x0080;`
    Const(String, u64),
    /// A dictionary's member.
    Field(String),
    /// An enumeration's string.
    Value(String),
    /// `readonly setlike<DOMString>;`
    Setlike,
    Constructor,
}

pub struct Block {
    pub kind: Kind,
    pub name: String,
    pub members: Vec<Member>,
}

pub struct Idl {
    pub blocks: Vec<Block>,
}

/// A member the package puts somewhere other than on the interface that
/// declares it, and why. Each is still checked, elsewhere: the entry names
/// where, so this list cannot become a place to hide a gap.
pub struct Elsewhere {
    pub owner: &'static str,
    pub member: &'static str,
    pub why: &'static str,
}

/// What a probe is written against.
pub struct Probe<'a> {
    /// The specifier the surface is imported from.
    pub module: &'a str,
    /// The blocks this surface owns, where the file holds more than one.
    /// Empty means all of them.
    pub only: &'a [&'a str],
    pub elsewhere: &'a [Elsewhere],
    pub renamed: &'a [Renamed],
    /// What the generated program prints when it has checked everything.
    pub done: &'a str,
    /// The blocks that live in another realm than the module's, where the
    /// standard has one.
    pub realm: Option<&'a Realm<'a>>,
}

/// A global scope of the standard's own that a program reaches only from a
/// file of its own, the way `AudioWorkletGlobalScope` is what a file an
/// `addModule` reached sees and nothing else does. Its names are globals
/// there and nowhere else, so they are checked in that file, by name, with
/// nothing imported.
pub struct Realm<'a> {
    /// The blocks checked there.
    pub blocks: &'a [&'a str],
    /// Those of them that are the global scope itself, whose members are
    /// bindings of the realm rather than members of a type.
    pub scopes: &'a [&'a str],
    /// The file the checks are written to, beside the probe.
    pub file: &'a str,
    /// What the probe does to reach that file, which the compiler follows.
    pub enter: &'a str,
}

impl Probe<'_> {
    fn covers(&self, name: &str) -> bool {
        (self.only.is_empty() || self.only.contains(&name)) && !self.elsewhere_realm(name)
    }

    fn elsewhere_realm(&self, name: &str) -> bool {
        self.realm.is_some_and(|r| r.blocks.contains(&name))
    }
}

/// The TypeScript name standing for an IDL interface this package does not
/// declare under that name.
pub struct Renamed {
    pub owner: &'static str,
    /// The type expression to index into, which need not be a name.
    pub ts: &'static str,
}

impl Idl {
    pub fn parse(source: &str) -> Result<Idl, String> {
        // Byte offsets stand for character ones below, which is true of this
        // file and is checked rather than assumed: a re-pin that brought a
        // non-ASCII byte in would otherwise slice one in half and panic.
        if !source.is_ascii() {
            return Err("the pinned IDL is not ASCII, which this reader takes it to be".into());
        }
        let text = strip_comments(source);
        let mut blocks: Vec<Block> = Vec::new();
        let mut includes: Vec<(String, String)> = Vec::new();
        for (header, body) in declarations(&text)? {
            let header = squeeze(&strip_attributes(&header));
            let Some(body) = body else {
                // `Navigator includes NavigatorGPU;`, and the typedefs, which
                // name no members.
                if let Some((target, mixin)) = header.split_once(" includes ") {
                    includes.push((target.trim().to_string(), mixin.trim().to_string()));
                }
                continue;
            };
            let Some((kind, name)) = declared(&header) else { continue };
            let members = if kind == Kind::Enum { values(&body) } else { members(&body)? };
            // `partial interface GPUDevice` is more of the interface and not
            // a second one, which is what the standard uses to group the
            // members a feature adds.
            match blocks.iter().position(|b: &Block| b.name == name) {
                Some(at) => blocks[at].members.extend(members),
                None => blocks.push(Block { kind, name, members }),
            }
        }
        // A mixin has no name in TypeScript: `GPUObjectBase` is `label` on
        // every object, and the includer is where the standard says to look
        // for it.
        for (target, mixin) in includes {
            let Some(from) = blocks.iter().position(|b| b.name == mixin) else { continue };
            let taken = blocks[from].members.clone();
            match blocks.iter().position(|b| b.name == target) {
                Some(to) => blocks[to].members.extend(taken),
                None => blocks.push(Block { kind: Kind::Interface, name: target, members: taken }),
            }
        }
        blocks.retain(|b| b.kind != Kind::Mixin);
        if blocks.is_empty() {
            return Err("the pinned IDL declares nothing".into());
        }
        Ok(Idl { blocks })
    }

    pub fn members(&self) -> usize {
        self.blocks.iter().map(|b| b.members.len()).sum()
    }

    /// What a probe is written against: where the surface is imported from,
    /// which of the IDL's blocks are this surface's, and the two lists of
    /// what is not where the standard puts it.
    ///
    /// A standard whose file holds more than one surface needs `only`:
    /// `html.idl` is the whole of HTML and the canvas is thirty of its
    /// blocks, where `webgpu.idl` is nothing but WebGPU and names none.
    pub fn probe(&self, into: &Probe<'_>) -> String {
        let mut types: BTreeSet<&str> = BTreeSet::new();
        let mut values: BTreeSet<&str> = BTreeSet::new();
        let mut n = 0usize;
        let body = self.checks(into, |name| into.covers(name), &[], &mut types, &mut values, &mut n);
        let mut out = String::from(HEADER);
        // A name imported as a value is a type as well, and importing it twice
        // is a redeclaration `tsc` and the binder both refuse.
        let _ = writeln!(out, "import type {{");
        for t in types.iter().filter(|t| !values.contains(*t)) {
            let _ = writeln!(out, "  {t},");
        }
        let _ = writeln!(out, "}} from {:?};", into.module);
        if !values.is_empty() {
            let _ = writeln!(out, "import {{ {} }} from {:?};",
                values.iter().copied().collect::<Vec<_>>().join(", "), into.module);
        }
        out.push_str(FAIL);
        out.push_str(&body);
        if let Some(realm) = into.realm {
            let _ = writeln!(out, "\n{}", realm.enter);
        }
        let _ = writeln!(out, "\nconsole.log({:?});", into.done);
        out
    }

    /// The checks for the blocks a realm holds, as the file the probe
    /// reaches, where the probe has one.
    pub fn realm_probe(&self, into: &Probe<'_>) -> Option<String> {
        let realm = into.realm?;
        let mut types: BTreeSet<&str> = BTreeSet::new();
        let mut values: BTreeSet<&str> = BTreeSet::new();
        // Numbered past anything the probe itself could reach, so a
        // diagnostic's `M{n}` is one line in one file.
        let mut n = 100_000usize;
        let body = self.checks(into, |name| realm.blocks.contains(&name), realm.scopes, &mut types, &mut values, &mut n);
        let mut out = String::from(HEADER);
        out.push_str(FAIL);
        out.push_str(&body);
        Some(out)
    }

    fn checks<'s>(
        &'s self,
        into: &Probe<'_>,
        covers: impl Fn(&str) -> bool,
        scopes: &[&str],
        types: &mut BTreeSet<&'s str>,
        values: &mut BTreeSet<&'s str>,
        n: &mut usize,
    ) -> String {
        let elsewhere = into.elsewhere;
        let renamed = into.renamed;
        let mut body = String::new();
        for block in &self.blocks {
            if !covers(&block.name) {
                continue;
            }
            // A global scope's members are the realm's own bindings, so each
            // is its name read as a value.
            let scope = scopes.contains(&block.name.as_str());
            let ts = renamed.iter().find(|r| r.owner == block.name).map(|r| r.ts);
            if ts.is_none() && block.kind != Kind::Namespace && !scope {
                types.insert(&block.name);
            }
            let owner = ts.unwrap_or(&block.name);
            let _ = writeln!(body, "\n// {}", block.name);
            for member in &block.members {
                *n += 1;
                let n = *n;
                let skip = |name: &str| {
                    elsewhere.iter().any(|e| e.owner == block.name && e.member == name)
                };
                match member {
                    Member::Attribute(name) | Member::Field(name) => {
                        if skip(name) {
                            continue;
                        }
                        if scope {
                            let _ = writeln!(body, "type M{n} = typeof {name};");
                        } else {
                            let _ = writeln!(body, "type M{n} = {owner}[\"{name}\"];");
                        }
                    }
                    Member::Operation(name) => {
                        if skip(name) {
                            continue;
                        }
                        // Declared as an operation, so it has to be callable:
                        // a property of the same name would satisfy the line
                        // above and is not what the standard declares.
                        if scope {
                            let _ = writeln!(body, "type M{n} = typeof {name};");
                        } else {
                            let _ = writeln!(body, "type M{n} = {owner}[\"{name}\"];");
                        }
                        let _ = writeln!(
                            body,
                            "const c{n}: M{n} extends (...a: never[]) => unknown ? true : false = true;"
                        );
                    }
                    Member::Static(name) => {
                        if skip(name) {
                            continue;
                        }
                        values.insert(&block.name);
                        let _ = writeln!(body, "type M{n} = (typeof {owner})[\"{name}\"];");
                        let _ = writeln!(
                            body,
                            "const c{n}: M{n} extends (...a: never[]) => unknown ? true : false = true;"
                        );
                    }
                    Member::Const(name, value) => {
                        values.insert(&block.name);
                        let _ = writeln!(
                            body,
                            "if ({owner}.{name} !== {value}) fail(\"{owner}.{name}\");"
                        );
                    }
                    Member::Setlike => {
                        let _ = writeln!(body, "type M{n}h = {owner}[\"has\"];");
                        let _ = writeln!(body, "type M{n}s = {owner}[\"size\"];");
                    }
                    Member::Constructor => {
                        values.insert(&block.name);
                        let _ = writeln!(
                            body,
                            "const c{n}: typeof {owner} extends new (...a: never[]) => unknown ? true : false = true;"
                        );
                    }
                    Member::Value(_) => {}
                }
            }
            if block.kind == Kind::Enum {
                let all: Vec<String> = block
                    .members
                    .iter()
                    .filter_map(|m| match m {
                        Member::Value(v) => Some(format!("{v:?}")),
                        _ => None,
                    })
                    .collect();
                if all.is_empty() {
                    continue;
                }
                let n = *n;
                let union = all.join(" | ");
                // Both directions: every value the standard declares is in
                // the union, and the union holds nothing the standard does
                // not. One without the other passes a package that answers a
                // format nobody asked for.
                let _ = writeln!(body, "const e{n}: {owner}[] = [{}];", all.join(", "));
                let _ = writeln!(
                    body,
                    "const x{n}: {owner} extends {union} ? true : false = true;"
                );
            }
        }
        body
    }
}

const HEADER: &str = "// Generated from a pinned IDL by the gate.\n\
     // Every line names a member the standard declares. Do not edit: the\n\
     // IDL is the source, and the gate writes this again.\n\n";

const FAIL: &str = "\nfunction fail(what: string): void {\n  \
     throw new Error(`${what} is not the value the pinned IDL gives it`);\n}\n";

fn clip(line: &str) -> String {
    // An enumeration's diagnostic carries the whole union, which is a
    // thousand characters of formats nobody is reading here.
    match line.char_indices().nth(160) {
        Some((at, _)) => format!("{}...", &line[..at]),
        None => line.to_string(),
    }
}

/// The compiler's diagnostics with the generated file's name taken off them.
/// What a reader needs is the member, and the path is a scratch directory
/// with a process number in it.
pub fn diagnostics(text: &str, errors: usize) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut left = errors;
    for line in text.lines() {
        match line.split_once(": error: ") {
            Some((_, message)) => {
                if left == 0 {
                    break;
                }
                left -= 1;
                out.push(format!("  {}", clip(message)));
            }
            // The source line the compiler echoes under a diagnostic, which
            // is the probe's own and names the member.
            None if left < errors && !line.trim().is_empty() => {
                out.push(format!("  {}", clip(line.trim())));
            }
            None => {}
        }
    }
    out.join("\n")
}

/// Everything outside a string, with `//` to the end of its line removed.
fn strip_comments(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    for line in source.lines() {
        let mut quoted = false;
        let bytes = line.as_bytes();
        let mut end = line.len();
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'"' => quoted = !quoted,
                b'/' if !quoted && bytes.get(i + 1) == Some(&b'/') => {
                    end = i;
                    break;
                }
                _ => {}
            }
            i += 1;
        }
        out.push_str(&line[..end]);
        out.push('\n');
    }
    out
}

/// Each top-level declaration as its header and, where it has one, its body.
fn declarations(text: &str) -> Result<Vec<(String, Option<String>)>, String> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    let mut header = String::new();
    while i < bytes.len() {
        match bytes[i] {
            b';' => {
                if !header.trim().is_empty() {
                    out.push((std::mem::take(&mut header), None));
                }
                header.clear();
                i += 1;
            }
            b'{' => {
                let start = i + 1;
                let mut depth = 1;
                let mut j = start;
                while j < bytes.len() && depth > 0 {
                    match bytes[j] {
                        b'{' => depth += 1,
                        b'}' => depth -= 1,
                        _ => {}
                    }
                    j += 1;
                }
                if depth != 0 {
                    return Err("the pinned IDL has an unclosed block".into());
                }
                out.push((std::mem::take(&mut header), Some(text[start..j - 1].to_string())));
                header.clear();
                i = j;
                // The `;` that closes the declaration.
                while i < bytes.len() && bytes[i] != b';' {
                    i += 1;
                }
                i += 1;
            }
            c => {
                header.push(c as char);
                i += 1;
            }
        }
    }
    Ok(out)
}

/// A declaration's leading `[Exposed=(Window, Worker), SecureContext]`.
fn strip_attributes(header: &str) -> String {
    let mut out = String::with_capacity(header.len());
    let mut depth = 0usize;
    for c in header.chars() {
        match c {
            '[' => depth += 1,
            ']' => depth = depth.saturating_sub(1),
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out
}

fn squeeze(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What a header declares, where it declares a block with members.
fn declared(header: &str) -> Option<(Kind, String)> {
    let header = header.strip_prefix("partial ").unwrap_or(header);
    let (kind, rest) = [
        (Kind::Mixin, "interface mixin "),
        (Kind::Interface, "interface "),
        (Kind::Dictionary, "dictionary "),
        (Kind::Namespace, "namespace "),
        (Kind::Enum, "enum "),
    ]
    .into_iter()
    .find_map(|(kind, prefix)| header.strip_prefix(prefix).map(|rest| (kind, rest)))?;
    let name: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
    (!name.is_empty()).then_some((kind, name))
}

/// An enumeration's strings.
fn values(body: &str) -> Vec<Member> {
    body.split(',')
        .filter_map(|part| {
            let part = part.trim();
            let inner = part.strip_prefix('"')?.strip_suffix('"')?;
            Some(Member::Value(inner.to_string()))
        })
        .collect()
}

/// A block's members, one per semicolon its own nesting does not swallow.
fn members(body: &str) -> Result<Vec<Member>, String> {
    let mut out = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut depth = 0i32;
    let mut current = String::new();
    for c in body.chars() {
        match c {
            '(' | '<' | '[' => depth += 1,
            ')' | '>' | ']' => depth -= 1,
            ';' if depth == 0 => {
                if let Some(m) = member(&squeeze(&current))? {
                    let name = match &m {
                        Member::Attribute(n) | Member::Operation(n) | Member::Field(n) => n.clone(),
                        Member::Static(n) => format!("static {n}"),
                        Member::Const(n, _) => n.clone(),
                        Member::Setlike => "setlike".into(),
                        Member::Constructor => "constructor".into(),
                        Member::Value(v) => v.clone(),
                    };
                    // An overload is one member declared twice.
                    if seen.insert(name) {
                        out.push(m);
                    }
                }
                current.clear();
                continue;
            }
            _ => {}
        }
        current.push(c);
    }
    Ok(out)
}

fn member(text: &str) -> Result<Option<Member>, String> {
    let text = squeeze(&strip_attributes(text));
    if text.is_empty() {
        return Ok(None);
    }
    // `webaudio.idl` writes `constructor (...)` with a space, which is still
    // the constructor and not an operation named `constructor`.
    if text.strip_prefix("constructor").is_some_and(|rest| rest.trim_start().starts_with('(')) {
        return Ok(Some(Member::Constructor));
    }
    // HTML's own shapes, which `webgpu.idl` has none of. A stringifier is
    // `toString`, an iterable is `Symbol.iterator`, and neither is a member a
    // name reaches; an unnamed getter is `x[i]`.
    let text = text.strip_prefix("stringifier").map(str::trim).unwrap_or(&text).to_string();
    let text = text.strip_prefix("inherit ").unwrap_or(&text).to_string();
    if text.is_empty() || ["iterable<", "async iterable<", "async_iterable<", "maplike<", "readonly maplike<"]
        .iter()
        .any(|p| text.starts_with(p))
    {
        return Ok(None);
    }
    let text = match ["getter ", "setter ", "deleter "].iter().find_map(|p| text.strip_prefix(p)) {
        Some(rest) => {
            let open = matching(rest).ok_or_else(|| format!("a special operation with no arguments: {text}"))?;
            let head = rest[..open].trim();
            // An unnamed special operation (`getter ImageTrack (unsigned long index)`)
            // carries only its return type before `(`, with no operation name.
            if head.is_empty() || head.ends_with(')') || !head.contains(char::is_whitespace) {
                return Ok(None);
            }
            rest.to_string()
        }
        None => text,
    };
    let bare = text.strip_prefix("readonly ").unwrap_or(&text);
    if let Some(rest) = bare.strip_prefix("static ")
        && rest.ends_with(')')
    {
        let open = matching(rest).ok_or_else(|| format!("a static operation with no arguments: {text}"))?;
        let name = last_word(&rest[..open]).ok_or_else(|| format!("a static operation with no name: {text}"))?;
        return Ok(Some(Member::Static(name)));
    }
    let bare = bare.strip_prefix("static ").unwrap_or(bare);
    if bare.starts_with("setlike<") {
        return Ok(Some(Member::Setlike));
    }
    if let Some(rest) = bare.strip_prefix("const ") {
        let (head, value) = rest
            .split_once('=')
            .ok_or_else(|| format!("a constant with no value: {text}"))?;
        let name = last_word(head).ok_or_else(|| format!("a constant with no name: {text}"))?;
        let value = value.trim();
        let parsed = match value.strip_prefix("0x") {
            Some(hex) => u64::from_str_radix(hex, 16),
            None => value.parse(),
        }
        .map_err(|_| format!("a constant whose value does not read: {text}"))?;
        return Ok(Some(Member::Const(name, parsed)));
    }
    if let Some(rest) = bare.strip_prefix("attribute ") {
        let name = last_word(rest).ok_or_else(|| format!("an attribute with no name: {text}"))?;
        return Ok(Some(Member::Attribute(name)));
    }
    // An operation is the only member whose text closes with its arguments.
    if text.ends_with(')') {
        let open = matching(&text).ok_or_else(|| format!("an operation with no arguments: {text}"))?;
        let name = last_word(&text[..open]).ok_or_else(|| format!("an operation with no name: {text}"))?;
        return Ok(Some(Member::Operation(name)));
    }
    let head = text.split('=').next().unwrap_or(&text);
    let name = last_word(head).ok_or_else(|| format!("a member with no name: {text}"))?;
    Ok(Some(Member::Field(name)))
}

/// The `(` that the final `)` closes.
fn matching(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut depth = 0i32;
    for i in (0..bytes.len()).rev() {
        match bytes[i] {
            b')' => depth += 1,
            b'(' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// The identifier a declaration ends with, its type standing before it.
fn last_word(text: &str) -> Option<String> {
    let word: String = text
        .trim()
        .chars()
        .rev()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    (!word.is_empty()).then_some(word)
}
