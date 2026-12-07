//! Regular expressions, parsed here and compiled where they are written.
//!
//! `src/api/regexp.rs` carries the measurements. What this file compiles is
//! the subset that needs no backtracking stack: a sequence of single-character
//! tests, groups, alternation, and quantifiers over a single character. A
//! greedy quantifier over one character is a count and a walk back, which
//! needs no stack at all, and that covers every pattern real code writes to
//! pick apart a command line.
//!
//! Everything else ECMAScript allows, a backreference, lookaround, a count
//! over a group, `u` and `v`, is read by oxc's parser for its groups and
//! matched by libregexp behind the same signature: `Regex::backtrack`.

pub mod emit;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Flags {
    /// `g`: the operation walks every match rather than the first.
    pub global: bool,
    /// `i`: a letter matches either case.
    pub ignore_case: bool,
    /// `m`: `^` and `$` match at a line break as well as at the ends.
    pub multiline: bool,
    /// `s`: `.` matches a line break too.
    pub dot_all: bool,
    /// One position to try, and it is `lastIndex`. What a tokeniser wants:
    /// each pattern attempted where the cursor is, and the one that matches
    /// moves it on.
    pub sticky: bool,
    /// `u`: the pattern reads code points, and `\p{...}` and `\u{...}` mean
    /// what they say.
    pub unicode: bool,
    /// `v`: `u` with set operations in a class.
    pub unicode_sets: bool,
    /// `d`: produce match indices for substrings and capture groups.
    pub has_indices: bool,
}

impl Flags {
    /// Whether a pattern carrying these keeps `lastIndex`, which decides
    /// whether a name bound to one can be the compiled matcher or has to be
    /// the object. Both flags read that field and write it back; the other
    /// three change what matches and nothing else.
    pub fn stateful(&self) -> bool {
        self.global || self.sticky
    }

    /// The flags as a program reads them back, in the order the specification
    /// lists them, which is what `RegExp.prototype.flags` answers.
    pub fn text(&self) -> String {
        // Alphabetical, which is the order the specification lists them in and
        // what a program reads back whatever order it wrote them.
        let mut out = String::new();
        if self.has_indices {
            out.push('d');
        }
        if self.global {
            out.push('g');
        }
        if self.ignore_case {
            out.push('i');
        }
        if self.multiline {
            out.push('m');
        }
        if self.dot_all {
            out.push('s');
        }
        if self.unicode {
            out.push('u');
        }
        if self.unicode_sets {
            out.push('v');
        }
        // Last, which is where the specification's `dgimsuvy` puts it.
        if self.sticky {
            out.push('y');
        }
        out
    }
}

/// One character position's test, as the set of code points that pass it.
///
/// Ranges rather than a bitmap: a class is written once and tested many times,
/// and the emitted test is a chain of compares the optimiser turns into
/// whatever it likes. A bitmap would be a load and a shift, which is not
/// obviously better for the two or three ranges a real class has.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Set {
    pub ranges: Vec<(u32, u32)>,
    pub negated: bool,
}

impl Set {
    fn one(c: u32) -> Set {
        Set { ranges: vec![(c, c)], negated: false }
    }
    fn range(a: u32, b: u32) -> Set {
        Set { ranges: vec![(a, b)], negated: false }
    }
    /// Whether every code point this admits is below 128, which is what lets
    /// the emitted test look at one byte.
    pub fn is_ascii(&self) -> bool {
        !self.negated && self.ranges.iter().all(|(_, b)| *b < 128)
    }
    /// The same test with both cases of every letter in it.
    fn fold_case(&self) -> Set {
        let mut out = self.ranges.clone();
        for (a, b) in &self.ranges {
            for c in *a..=*b {
                if let Some(u) = char::from_u32(c) {
                    for f in [u.to_ascii_lowercase(), u.to_ascii_uppercase()] {
                        let f = f as u32;
                        if f != c {
                            out.push((f, f));
                        }
                    }
                }
            }
            if b - a > 128 {
                break;
            }
        }
        out.sort_unstable();
        out.dedup();
        Set { ranges: out, negated: self.negated }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Node {
    /// One character that has to be in the set.
    Class(Set),
    /// The start of the subject, or of a line under `m`.
    Start,
    /// The end of the subject, or of a line under `m`.
    End,
    /// `\b` and `\B`.
    Boundary(bool),
    /// A quantified single character. `greedy` is what decides whether the
    /// walk back starts from the longest run or the shortest.
    Repeat { of: Set, min: u32, max: Option<u32>, greedy: bool },
    /// `(...)`, `(?:...)` and the alternation inside either. The index is the
    /// capture number, counting from one, where it captures.
    Group { index: Option<u32>, alts: Vec<Vec<Node>> },
}

#[derive(Clone, Debug)]
pub struct Regex {
    pub source: String,
    pub flags: Flags,
    /// Each named group, with the number it captures under. What `.groups`
    /// answers is built from this, so a name a pattern never declared is not a
    /// key rather than an empty one.
    pub names: Vec<(String, u32)>,
    /// The top level, which is an alternation like any group.
    pub alts: Vec<Vec<Node>>,
    /// How many capture groups, so the emitted matcher knows how many pairs of
    /// positions to keep.
    pub groups: u32,
    /// Matched by libregexp in the runtime rather than by emitted code: the
    /// pattern needs a backtracking stack or reads code points, and `alts` is
    /// empty. The matcher keeps the emitted one's signature, so nothing that
    /// calls one can tell.
    pub backtrack: bool,
    /// Each group that a match can leave out, by number: one under an
    /// alternation, a count that may be zero, or a negative lookaround. A
    /// replacement function is handed `undefined` for it, so its parameter
    /// is `string | undefined` where every other group's is a `string`.
    pub optional: Vec<u32>,
}

/// Which accessor of a `RegExp` object a pattern written down answers for
/// itself, and from what.
///
/// The name alone decides both, which is what lets the checker type the read
/// with no pattern in hand and the builder fold it with one, off a single
/// list. Before this, `const r = /ab+c/gi; r.source` was an error saying the
/// member does not exist: the two types print the same and only the object
/// has a surface, so nine built accessors were unreachable through the form
/// nearly every program writes.
///
/// `lastIndex` reads zero because a pattern that moves one is never compiled:
/// `Flags::stateful` sends `g` and `y` to the object instead. `unicode` and
/// `hasIndices` read zero for a second reason, `u`, `v` and `d` being refused
/// where a pattern is parsed.
pub enum Accessor {
    /// The pattern between the slashes.
    Source,
    /// The flags in the order a program reads them back.
    FlagText,
    /// One flag.
    Flag(fn(&Flags) -> bool),
    /// A number that is always zero.
    Zero,
}

pub fn accessor(prop: &str) -> Option<Accessor> {
    Some(match prop {
        "source" => Accessor::Source,
        "flags" => Accessor::FlagText,
        "global" => Accessor::Flag(|f| f.global),
        "ignoreCase" => Accessor::Flag(|f| f.ignore_case),
        "multiline" => Accessor::Flag(|f| f.multiline),
        "dotAll" => Accessor::Flag(|f| f.dot_all),
        "sticky" => Accessor::Flag(|f| f.sticky),
        "unicode" => Accessor::Flag(|f| f.unicode),
        "unicodeSets" => Accessor::Flag(|f| f.unicode_sets),
        "hasIndices" => Accessor::Flag(|f| f.has_indices),
        "lastIndex" => Accessor::Zero,
        _ => return None,
    })
}

/// The most capture groups a matcher fills; `TS_RE_MAX_CAPS` in
/// `runtime/regex.c` is the room every caller keeps for them.
pub const MAX_GROUPS: u32 = 64;

pub fn parse(source: &str, flags: &str) -> Result<Regex, String> {
    let re = parse_any(source, flags)?;
    if re.groups > MAX_GROUPS {
        return Err(format!("a pattern with more than {MAX_GROUPS} capture groups is not supported"));
    }
    Ok(re)
}

fn parse_any(source: &str, flags: &str) -> Result<Regex, String> {
    let mut f = Flags::default();
    for c in flags.chars() {
        match c {
            'g' => f.global = true,
            'i' => f.ignore_case = true,
            'm' => f.multiline = true,
            's' => f.dot_all = true,
            'y' => f.sticky = true,
            'u' => f.unicode = true,
            'v' => f.unicode_sets = true,
            'd' => f.has_indices = true,
            other => return Err(format!("`{other}` is not a regular expression flag")),
        }
    }
    if !f.unicode && !f.unicode_sets {
        let mut p = Parser { s: source.chars().collect(), i: 0, groups: 0, names: Vec::new(), flags: f };
        if let Ok(alts) = p.alternation()
            && p.i == p.s.len()
        {
            let mut optional = Vec::new();
            optional_groups(&alts, alts.len() > 1, &mut optional);
            return Ok(Regex {
                source: source.to_string(),
                flags: f,
                names: p.names,
                alts,
                groups: p.groups,
                backtrack: false,
                optional,
            });
        }
    }
    backtracking(source, flags, f)
}

fn optional_groups(alts: &[Vec<Node>], under: bool, out: &mut Vec<u32>) {
    for alt in alts {
        for n in alt {
            if let Node::Group { index, alts: inner } = n {
                if under && let Some(g) = index {
                    out.push(*g);
                }
                optional_groups(inner, under || inner.len() > 1, out);
            }
        }
    }
}

/// A pattern the emitted code cannot match, read by the ECMAScript grammar
/// for its groups and refused here when that grammar refuses it, so a pattern
/// that would throw a `SyntaxError` where it is written is a compile error.
fn backtracking(source: &str, flags: &str, f: Flags) -> Result<Regex, String> {
    use oxc_regular_expression::ast::{Disjunction, LookAroundAssertionKind, Term};
    struct Seen {
        groups: u32,
        names: Vec<(String, u32)>,
        optional: Vec<u32>,
    }
    fn walk(d: &Disjunction<'_>, under: bool, seen: &mut Seen) {
        let under = under || d.body.len() > 1;
        for alt in &d.body {
            for t in &alt.body {
                term(t, under, seen);
            }
        }
    }
    fn term(t: &Term<'_>, under: bool, seen: &mut Seen) {
        match t {
            Term::CapturingGroup(g) => {
                seen.groups += 1;
                if let Some(n) = &g.name {
                    seen.names.push((n.to_string(), seen.groups));
                }
                if under {
                    seen.optional.push(seen.groups);
                }
                walk(&g.body, under, seen);
            }
            Term::IgnoreGroup(g) => walk(&g.body, under, seen),
            Term::LookAroundAssertion(l) => {
                let negative = matches!(
                    l.kind,
                    LookAroundAssertionKind::NegativeLookahead | LookAroundAssertionKind::NegativeLookbehind
                );
                walk(&l.body, under || negative, seen);
            }
            Term::Quantifier(q) => term(&q.body, under || q.min == 0, seen),
            _ => {}
        }
    }
    let allocator = oxc_allocator::Allocator::default();
    let pattern = oxc_regular_expression::LiteralParser::new(
        &allocator,
        source,
        Some(flags),
        oxc_regular_expression::Options::default(),
    )
    .parse()
    .map_err(|e| e.to_string())?;
    let mut seen = Seen { groups: 0, names: Vec::new(), optional: Vec::new() };
    walk(&pattern.body, false, &mut seen);
    Ok(Regex {
        source: source.to_string(),
        flags: f,
        names: seen.names,
        alts: Vec::new(),
        groups: seen.groups,
        backtrack: true,
        optional: seen.optional,
    })
}

struct Parser {
    s: Vec<char>,
    i: usize,
    groups: u32,
    names: Vec<(String, u32)>,
    flags: Flags,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.s.get(self.i).copied()
    }
    fn eat(&mut self, c: char) -> bool {
        if self.peek() == Some(c) {
            self.i += 1;
            return true;
        }
        false
    }
    fn next(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.i += 1;
        Some(c)
    }

    fn alternation(&mut self) -> Result<Vec<Vec<Node>>, String> {
        let mut alts = vec![self.sequence()?];
        while self.eat('|') {
            alts.push(self.sequence()?);
        }
        Ok(alts)
    }

    fn sequence(&mut self) -> Result<Vec<Node>, String> {
        let mut out = Vec::new();
        while let Some(c) = self.peek() {
            if c == '|' || c == ')' {
                break;
            }
            let node = self.atom()?;
            out.push(self.quantified(node)?);
        }
        Ok(out)
    }

    /// A quantifier applies to the atom before it. Over a single character it
    /// is a count; over anything else it would need the stack, so it is
    /// refused by name.
    fn quantified(&mut self, node: Node) -> Result<Node, String> {
        let (min, max) = match self.peek() {
            Some('*') => {
                self.i += 1;
                (0, None)
            }
            Some('+') => {
                self.i += 1;
                (1, None)
            }
            Some('?') => {
                self.i += 1;
                (0, Some(1))
            }
            Some('{') if self.braces_ahead() => {
                self.i += 1;
                let min = self.number()?;
                let max = if self.eat(',') {
                    if self.peek() == Some('}') { None } else { Some(self.number()?) }
                } else {
                    Some(min)
                };
                if !self.eat('}') {
                    return Err("a `{n,m}` count needs a closing brace".into());
                }
                (min, max)
            }
            _ => return Ok(node),
        };
        let greedy = !self.eat('?');
        let Node::Class(of) = node else {
            return Err(
                "a count over a group needs a backtracking stack, which this compiler \
                 does not have yet; only a single character may be repeated"
                    .into(),
            );
        };
        if let Some(m) = max
            && m < min
        {
            return Err(format!("a count of {min}..{m} can never match"));
        }
        Ok(Node::Repeat { of, min, max, greedy })
    }

    /// Whether a `{` starts a count rather than being a literal brace, which
    /// it is when what follows is not a number.
    fn braces_ahead(&self) -> bool {
        let mut j = self.i + 1;
        let start = j;
        while j < self.s.len() && self.s[j].is_ascii_digit() {
            j += 1;
        }
        if j == start {
            return false;
        }
        if j < self.s.len() && self.s[j] == ',' {
            j += 1;
            while j < self.s.len() && self.s[j].is_ascii_digit() {
                j += 1;
            }
        }
        j < self.s.len() && self.s[j] == '}'
    }

    fn number(&mut self) -> Result<u32, String> {
        let start = self.i;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.i += 1;
        }
        if start == self.i {
            return Err("a count needs a number".into());
        }
        self.s[start..self.i]
            .iter()
            .collect::<String>()
            .parse()
            .map_err(|_| "this count is too large".to_string())
    }

    fn atom(&mut self) -> Result<Node, String> {
        let Some(c) = self.next() else { return Err("this pattern ends early".into()) };
        match c {
            '^' => Ok(Node::Start),
            '$' => Ok(Node::End),
            '.' => Ok(Node::Class(if self.flags.dot_all {
                Set { ranges: vec![], negated: true }
            } else {
                // Everything but the four line terminators, which is what `.`
                // means without `s`.
                Set {
                    ranges: vec![(0x0a, 0x0a), (0x0d, 0x0d), (0x2028, 0x2029)],
                    negated: true,
                }
            })),
            '(' => self.group(),
            '[' => Ok(Node::Class(self.class()?)),
            '\\' => self.escape(),
            '*' | '+' | '?' => Err(format!("`{c}` has nothing before it to count")),
            ')' => Err("unbalanced `)` in this pattern".into()),
            other => Ok(Node::Class(self.literal(other))),
        }
    }

    fn literal(&self, c: char) -> Set {
        let s = Set::one(c as u32);
        if self.flags.ignore_case { s.fold_case() } else { s }
    }

    fn group(&mut self) -> Result<Node, String> {
        let index = if self.eat('?') {
            match self.next() {
                Some(':') => None,
                Some(c @ ('=' | '!')) => {
                    return Err(format!(
                        "a lookahead `(?{c}` needs a backtracking stack, which this \
                         compiler does not have yet"
                    ));
                }
                // `(?<name>` captures under a name; `(?<=` and `(?<!` are the
                // lookbehinds, which need the stack.
                Some('<') if !matches!(self.peek(), Some('=') | Some('!')) => {
                    let mut name = String::new();
                    while let Some(c) = self.peek() {
                        if c == '>' {
                            break;
                        }
                        name.push(c);
                        self.i += 1;
                    }
                    if !self.eat('>') {
                        return Err("a named group needs a closing `>`".into());
                    }
                    if name.is_empty() {
                        return Err("a named group needs a name".into());
                    }
                    if self.names.iter().any(|(n, _)| *n == name) {
                        return Err(format!("two groups are both named `{name}`"));
                    }
                    self.groups += 1;
                    self.names.push((name, self.groups));
                    Some(self.groups)
                }
                Some('<') => {
                    return Err(
                        "a lookbehind `(?<` needs a backtracking stack, which this \
                         compiler does not have yet".to_string()
                    );
                }
                _ => return Err("this group form is not supported".into()),
            }
        } else {
            self.groups += 1;
            Some(self.groups)
        };
        let alts = self.alternation()?;
        if !self.eat(')') {
            return Err("a group needs a closing parenthesis".into());
        }
        Ok(Node::Group { index, alts })
    }

    /// `[...]`, which is a set of characters and ranges, possibly negated.
    fn class(&mut self) -> Result<Set, String> {
        let negated = self.eat('^');
        let mut ranges: Vec<(u32, u32)> = Vec::new();
        let mut first = true;
        loop {
            let Some(c) = self.peek() else {
                return Err("a character class needs a closing bracket".into());
            };
            if c == ']' && !first {
                self.i += 1;
                break;
            }
            first = false;
            let lo = self.class_atom()?;
            match lo {
                ClassAtom::Set(s) => {
                    if s.negated {
                        // `[\D]` is every code point but the digits, and
                        // merging that into a positive list would need the
                        // complement written out.
                        if !ranges.is_empty() || self.peek() != Some(']') {
                            return Err(
                                "a negated escape has to be the whole class here, as in \
                                 `[\\D]`"
                                    .into(),
                            );
                        }
                        self.i += 1;
                        return Ok(Set { ranges: s.ranges, negated: !negated });
                    }
                    ranges.extend(s.ranges);
                }
                ClassAtom::Char(a) => {
                    // `a-z`, but a trailing `-` before `]` is a literal one.
                    if self.peek() == Some('-') && self.s.get(self.i + 1) != Some(&']') {
                        self.i += 1;
                        match self.class_atom()? {
                            ClassAtom::Char(b) => {
                                if b < a {
                                    return Err(format!(
                                        "the range `{}-{}` runs backwards",
                                        char::from_u32(a).unwrap_or('?'),
                                        char::from_u32(b).unwrap_or('?')
                                    ));
                                }
                                ranges.push((a, b));
                            }
                            ClassAtom::Set(_) => {
                                return Err("a range cannot end at a class escape".into())
                            }
                        }
                    } else {
                        ranges.push((a, a));
                    }
                }
            }
        }
        let s = Set { ranges, negated };
        Ok(if self.flags.ignore_case { s.fold_case() } else { s })
    }

    fn class_atom(&mut self) -> Result<ClassAtom, String> {
        let Some(c) = self.next() else {
            return Err("a character class needs a closing bracket".into());
        };
        if c != '\\' {
            return Ok(ClassAtom::Char(c as u32));
        }
        let Some(e) = self.next() else { return Err("this pattern ends in a backslash".into()) };
        match class_escape(e) {
            Some(s) => Ok(ClassAtom::Set(s)),
            None => Ok(ClassAtom::Char(self.char_escape(e)?)),
        }
    }

    fn escape(&mut self) -> Result<Node, String> {
        let Some(e) = self.next() else { return Err("this pattern ends in a backslash".into()) };
        if let Some(s) = class_escape(e) {
            return Ok(Node::Class(s));
        }
        match e {
            'b' => return Ok(Node::Boundary(true)),
            'B' => return Ok(Node::Boundary(false)),
            '1'..='9' => {
                return Err(format!(
                    "a backreference `\\{e}` needs a backtracking stack, which this \
                     compiler does not have yet"
                ));
            }
            'k' | 'p' | 'P' => {
                return Err(format!("`\\{e}` is not supported yet"));
            }
            _ => {}
        }
        let c = self.char_escape(e)?;
        Ok(Node::Class(self.literal(char::from_u32(c).unwrap_or('\u{fffd}'))))
    }

    /// The escapes that stand for one character.
    fn char_escape(&mut self, e: char) -> Result<u32, String> {
        Ok(match e {
            'n' => 0x0a,
            'r' => 0x0d,
            't' => 0x09,
            'f' => 0x0c,
            'v' => 0x0b,
            '0' => 0x00,
            'x' => self.hex(2)?,
            'u' => {
                if self.eat('{') {
                    let start = self.i;
                    while self.peek().is_some_and(|c| c != '}') {
                        self.i += 1;
                    }
                    let text: String = self.s[start..self.i].iter().collect();
                    if !self.eat('}') {
                        return Err("a `\\u{...}` escape needs a closing brace".into());
                    }
                    u32::from_str_radix(&text, 16)
                        .map_err(|_| format!("`\\u{{{text}}}` is not a code point"))?
                } else {
                    self.hex(4)?
                }
            }
            other => other as u32,
        })
    }

    fn hex(&mut self, n: usize) -> Result<u32, String> {
        let start = self.i;
        for _ in 0..n {
            if !self.peek().is_some_and(|c| c.is_ascii_hexdigit()) {
                return Err("a `\\x` or `\\u` escape needs its hex digits".into());
            }
            self.i += 1;
        }
        let text: String = self.s[start..self.i].iter().collect();
        u32::from_str_radix(&text, 16).map_err(|_| "this escape is not a number".to_string())
    }
}

enum ClassAtom {
    Char(u32),
    Set(Set),
}

/// The escapes that stand for a set rather than a character.
fn class_escape(e: char) -> Option<Set> {
    let digits = || Set::range('0' as u32, '9' as u32);
    let word = || Set {
        ranges: vec![
            ('a' as u32, 'z' as u32),
            ('A' as u32, 'Z' as u32),
            ('0' as u32, '9' as u32),
            ('_' as u32, '_' as u32),
        ],
        negated: false,
    };
    // What the specification's `WhiteSpace` and `LineTerminator` add up to.
    let space = || Set {
        ranges: vec![
            (0x09, 0x0d),
            (0x20, 0x20),
            (0xa0, 0xa0),
            (0x1680, 0x1680),
            (0x2000, 0x200a),
            (0x2028, 0x2029),
            (0x202f, 0x202f),
            (0x205f, 0x205f),
            (0x3000, 0x3000),
            (0xfeff, 0xfeff),
        ],
        negated: false,
    };
    let neg = |s: Set| Set { ranges: s.ranges, negated: true };
    Some(match e {
        'd' => digits(),
        'D' => neg(digits()),
        'w' => word(),
        'W' => neg(word()),
        's' => space(),
        'S' => neg(space()),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every pattern clap-ts writes, which is what this subset was drawn
    /// around. A pattern that stops parsing here is one the library cannot
    /// use.
    #[test]
    fn the_patterns_real_code_writes() {
        let cases = [
            (r"^-\d", ""),
            (r"-([a-z])", "g"),
            (r"[^a-zA-Z0-9_]", "g"),
            (r"\s+", ""),
            (r"\.[cm]?[jt]s$", ""),
            (r"\x1b\[[0-9;]*m", "g"),
            (r"\n{3,}", "g"),
            (r"^\.", "gm"),
            (r"([\\`*_\[\]<>|])", "g"),
            (r"^-+", ""),
        ];
        for (p, f) in cases {
            assert!(parse(p, f).is_ok(), "{p} failed: {:?}", parse(p, f).err());
        }
    }

    #[test]
    fn what_needs_a_stack_goes_to_the_backtracking_engine() {
        for p in [r"(ab)+", r"(?=x)", r"(a)\1", r"(?<=x)"] {
            let re = parse(p, "").unwrap_or_else(|e| panic!("{p}: {e}"));
            assert!(re.backtrack, "{p} would run on the matcher that has no stack");
        }
    }

    #[test]
    fn a_class_is_the_set_it_says() {
        let re = parse(r"[a-c0]", "").unwrap();
        let Node::Class(s) = &re.alts[0][0] else { panic!() };
        assert_eq!(s.ranges, vec![('a' as u32, 'c' as u32), ('0' as u32, '0' as u32)]);
        assert!(!s.negated);
        let re = parse(r"[^\n]", "").unwrap();
        let Node::Class(s) = &re.alts[0][0] else { panic!() };
        assert!(s.negated);
    }

    #[test]
    fn a_count_reads_its_bounds() {
        let re = parse(r"a{2,5}?", "").unwrap();
        let Node::Repeat { min, max, greedy, .. } = &re.alts[0][0] else { panic!() };
        assert_eq!((*min, *max, *greedy), (2, Some(5), false));
        // A brace that is not a count is a literal brace.
        let re = parse(r"a{x", "").unwrap();
        assert_eq!(re.alts[0].len(), 3);
    }

    #[test]
    fn ignoring_case_folds_both_ways() {
        let re = parse("a", "i").unwrap();
        let Node::Class(s) = &re.alts[0][0] else { panic!() };
        assert!(s.ranges.contains(&('A' as u32, 'A' as u32)));
        assert!(s.ranges.contains(&('a' as u32, 'a' as u32)));
    }
}
