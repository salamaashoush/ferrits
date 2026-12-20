//! The matcher for one pattern, as the LLVM function a use of it calls.
//!
//! Written as IR rather than through the mid-level representation because
//! everything here is below what that describes: bytes read out of a pointer,
//! a position walked forward and back, no allocation and nothing counted. The
//! function is a leaf that cannot throw and holds no reference, so none of the
//! machinery a body normally goes through has anything to do.
//!
//! The shape is one attempt per starting position:
//!
//! ```text
//! i64 @ts.re.<pattern>(ptr %d, i64 %len, i64 %from, ptr %caps)
//! ```
//!
//! answering where the match began, or -1. `%caps` is filled with the start
//! and end of the whole match and of every group, as byte offsets, with -1
//! for a group that did not take part.

use std::fmt::Write as _;

use super::{Node, Regex, Set};

/// A set's ranges, split by whether they need a character decoded to test.
type Ranges = Vec<(u32, u32)>;

pub struct Gen<'a> {
    re: &'a Regex,
    body: String,
    /// Every slot the matcher keeps, emitted together in the entry block.
    ///
    /// An `alloca` reached twice reserves twice: the attempt loop runs once
    /// per starting position, so a slot declared inside it would grow the
    /// frame by the length of the subject. Only the entry block runs once.
    slots: Vec<String>,
    tmp: u32,
    label: u32,
    /// The alloca each capture group's start and end live in.
    groups: Vec<(String, String)>,
    /// Whether a decoded character above the BMP hands the attempt to
    /// libregexp: without `u` such a character is two UTF-16 units, which a
    /// matcher stepping over code points cannot see.
    astral: bool,
}

/// How much subject has to be left before finding the next candidate is worth
/// a call rather than a few ordinary attempts.
const SKIP_MIN: i64 = 32;

/// The single literal ASCII byte every match has to begin with, when there is
/// one.
///
/// A position not holding that byte cannot start a match, and a long subject is
/// almost entirely such positions. Finding the next one with `memchr` instead of
/// attempting each is what every fast engine does, and it is the difference
/// between walking the subject once with a vector instruction and walking it
/// once per character.
///
/// Conservative on purpose: alternatives that do not agree, a class holding
/// more than the one character, a negated class, anything above ASCII and any
/// pattern whose first node is not a class at all all answer `None`, and the
/// matcher is emitted exactly as it was.
pub fn first_byte(re: &Regex) -> Option<u8> {
    let mut found: Option<u8> = None;
    for alt in &re.alts {
        // `^`, `$` and `\b` take no characters, so the first byte a match
        // consumes is behind them and the prefilter still applies. Stopping at
        // one of these left `/\bword/` attempting every position.
        let first = alt
            .iter()
            .find(|n| !matches!(n, Node::Start | Node::End | Node::Boundary(_)));
        let Some(Node::Class(set)) = first else { return None };
        if set.negated || set.ranges.len() != 1 {
            return None;
        }
        let (a, b) = set.ranges[0];
        if a != b || a >= 128 {
            return None;
        }
        match found {
            None => found = Some(a as u8),
            Some(c) if c == a as u8 => {}
            _ => return None,
        }
    }
    found
}

/// Every capture group inside these alternatives, however deeply nested.
fn group_ids(alts: &[Vec<Node>], out: &mut Vec<u32>) {
    for alt in alts {
        for n in alt {
            if let Node::Group { index, alts } = n {
                if let Some(g) = index {
                    out.push(*g);
                }
                group_ids(alts, out);
            }
        }
    }
}

/// Whether a pattern's matcher reaches for the decoder, which is the one
/// runtime function it can call.
pub fn needs_decoder(re: &Regex) -> bool {
    fn any(nodes: &[Node]) -> bool {
        nodes.iter().any(|n| match n {
            Node::Class(s) => wide(s),
            Node::Repeat { of, .. } => wide(of),
            Node::Group { alts, .. } => alts.iter().any(|a| any(a)),
            _ => false,
        })
    }
    fn wide(s: &Set) -> bool {
        s.negated || s.ranges.iter().any(|(_, b)| *b >= 128)
    }
    re.alts.iter().any(|a| any(a))
}

/// The whole function for one pattern.
pub fn matcher(re: &Regex, sym: &str) -> String {
    if re.backtrack {
        return backtracking(re, sym);
    }
    let mut g = Gen {
        re,
        body: String::new(),
        slots: Vec::new(),
        tmp: 0,
        label: 0,
        groups: Vec::new(),
        astral: false,
    };
    g.build(sym)
}

/// The pattern's text, its flags and the slot its bytecode is kept in, for a
/// matcher that runs on libregexp all or part of the time.
fn lre_globals(re: &Regex, sym: &str) -> String {
    fn bytes(text: &str) -> String {
        let mut out = String::new();
        for b in text.bytes() {
            if (b.is_ascii_graphic() && b != b'"' && b != b'\\') || b == b' ' {
                out.push(b as char);
            } else {
                let _ = write!(out, "\\{b:02X}");
            }
        }
        out
    }
    let flags = re.flags.text();
    format!(
        "\n@{sym}.src = private unnamed_addr constant [{} x i8] c\"{}\"\n\
         @{sym}.flags = private unnamed_addr constant [{} x i8] c\"{}\"\n\
         @{sym}.bc = internal global ptr null\n",
        re.source.len(),
        bytes(&re.source),
        flags.len(),
        bytes(&flags)
    )
}

/// The call that matches through libregexp, answering what the matcher would.
fn lre_call(re: &Regex, sym: &str, out: &str) -> String {
    format!(
        "{out} = call i64 @ts_re_lre_find(ptr @{sym}.bc, ptr @{sym}.src, i64 {}, ptr @{sym}.flags, \
         i64 {}, ptr %d, i64 %len, i64 %from, ptr %caps)",
        re.source.len(),
        re.flags.text().len()
    )
}

/// The same signature over libregexp, for a pattern `Regex::backtrack` marks.
/// The bytecode is compiled on the first call and held in a global of its own.
fn backtracking(re: &Regex, sym: &str) -> String {
    format!(
        "{}define internal i64 @{sym}(ptr noundef %d, i64 %len, i64 %from, ptr %caps) #0 {{\n\
         entry:\n  {}\n  ret i64 %r\n}}\n\
         define internal i1 @{sym}.test(ptr noundef %s) #0 {{\nentry:\n  \
         %d = call ptr @ts_str_flatten(ptr %s)\n  %n = call i64 @ts_str_bytes(ptr %s)\n  \
         %at = call i64 @{sym}(ptr %d, i64 %n, i64 0, ptr null)\n  %ok = icmp sge i64 %at, 0\n  \
         ret i1 %ok\n}}\n",
        lre_globals(re, sym),
        lre_call(re, sym, "%r")
    )
}

impl Gen<'_> {
    fn t(&mut self) -> String {
        self.tmp += 1;
        format!("%r{}", self.tmp)
    }
    fn l(&mut self, what: &str) -> String {
        self.label += 1;
        format!("{what}{}", self.label)
    }
    fn line(&mut self, s: impl AsRef<str>) {
        let _ = writeln!(self.body, "  {}", s.as_ref());
    }
    /// Reserves one slot, which the entry block declares.
    fn slot(&mut self, name: &str) {
        self.slots.push(name.to_string());
    }

    fn at(&mut self, label: &str) {
        let _ = writeln!(self.body, "{label}:");
    }

    fn build(&mut self, sym: &str) -> String {
        let ngroups = self.re.groups as usize;
        self.slot("%p");
        self.slot("%start");
        for i in 1..=ngroups {
            self.slot(&format!("%g{i}s"));
            self.slot(&format!("%g{i}e"));
            self.groups.push((format!("%g{i}s"), format!("%g{i}e")));
        }
        self.line("store i64 %from, ptr %start");
        self.line("br label %attempt");

        // One place to try, so the walk forward is not emitted at all. Two ways
        // to be in that position: every alternative begins at the subject's
        // start, or the pattern is sticky, which says the same thing about
        // wherever `%from` is rather than about position zero.
        let anchored = self.re.flags.sticky
            || (!self.re.flags.multiline
                && self.re.alts.iter().all(|a| matches!(a.first(), Some(Node::Start))));

        self.at("attempt");
        // Skip to the next position that could begin a match. Only when every
        // alternative starts on the same literal byte, and never for an
        // anchored pattern, which has one position to try and so nothing to
        // skip to.
        //
        // Two ways to find it, because one does not cover both sizes. Over a
        // long subject the helper is `memchr`, vectorised, and it is the whole
        // difference: attempting every position was thirty times node on a nine
        // kilobyte subject and is now ahead of it. Over a short one the call
        // costs more than the positions it would skip, so those are walked
        // here, one load and one compare each, which is less than the attempt
        // it replaces rather than more.
        if let (false, Some(c)) = (anchored, first_byte(self.re)) {
            let s0 = self.t();
            self.line(format!("{s0} = load i64, ptr %start"));
            let rem = self.t();
            self.line(format!("{rem} = sub i64 %len, {s0}"));
            // A match needs a character, so the end of the subject is not one.
            let empty = self.t();
            self.line(format!("{empty} = icmp sle i64 {rem}, 0"));
            let pick = self.l("pick");
            self.line(format!("br i1 {empty}, label %nomatch, label %{pick}"));

            let walk = self.l("walk");
            let call = self.l("scan");
            let go = self.l("seek");
            self.at(&pick);
            let far = self.t();
            self.line(format!("{far} = icmp sgt i64 {rem}, {SKIP_MIN}"));
            self.line(format!("br i1 {far}, label %{call}, label %{walk}"));

            self.at(&walk);
            let w = self.t();
            self.line(format!("{w} = load i64, ptr %start"));
            let pp = self.t();
            self.line(format!("{pp} = getelementptr inbounds i8, ptr %d, i64 {w}"));
            let b = self.t();
            self.line(format!("{b} = load i8, ptr {pp}"));
            let here = self.t();
            self.line(format!("{here} = icmp eq i8 {b}, {c}"));
            let bump = self.l("bump");
            self.line(format!("br i1 {here}, label %{go}, label %{bump}"));
            self.at(&bump);
            // One byte, not one character: the byte looked for is ASCII, so no
            // continuation byte can equal it and landing inside a character
            // only costs the compare that rejects it.
            let n = self.t();
            self.line(format!("{n} = add i64 {w}, 1"));
            self.line(format!("store i64 {n}, ptr %start"));
            let done = self.t();
            self.line(format!("{done} = icmp sge i64 {n}, %len"));
            self.line(format!("br i1 {done}, label %nomatch, label %{walk}"));

            self.at(&call);
            let hit = self.t();
            self.line(format!(
                "{hit} = call i64 @ts_re_skip(ptr %d, i64 %len, i64 {s0}, i32 {c})"
            ));
            let miss = self.t();
            self.line(format!("{miss} = icmp slt i64 {hit}, 0"));
            let place = self.l("place");
            self.line(format!("br i1 {miss}, label %nomatch, label %{place}"));
            self.at(&place);
            self.line(format!("store i64 {hit}, ptr %start"));
            self.line(format!("br label %{go}"));
            self.at(&go);
        }
        let s = self.t();
        self.line(format!("{s} = load i64, ptr %start"));
        self.line(format!("store i64 {s}, ptr %p"));
        for i in 1..=ngroups {
            self.line(format!("store i64 -1, ptr %g{i}s"));
            self.line(format!("store i64 -1, ptr %g{i}e"));
        }
        let matched = "matched".to_string();
        let next = "next".to_string();
        let alts = self.re.alts.clone();
        self.group(None, &alts, &[], 0, &matched, &next);

        self.at(&matched);
        // A test asks only whether there was a match, and passes no room for
        // the offsets. The branch folds away for either kind of caller.
        let want = self.t();
        self.line(format!("{want} = icmp ne ptr %caps, null"));
        let write = self.l("caps");
        let out = self.l("out");
        self.line(format!("br i1 {want}, label %{write}, label %{out}"));
        self.at(&write);
        let e = self.t();
        self.line(format!("{e} = load i64, ptr %p"));
        let s2 = self.t();
        self.line(format!("{s2} = load i64, ptr %start"));
        self.line(format!("store i64 {s2}, ptr %caps"));
        let c1 = self.t();
        self.line(format!("{c1} = getelementptr inbounds i64, ptr %caps, i64 1"));
        self.line(format!("store i64 {e}, ptr {c1}"));
        for i in 1..=ngroups {
            for (k, slot) in [(2 * i, format!("%g{i}s")), (2 * i + 1, format!("%g{i}e"))] {
                let v = self.t();
                self.line(format!("{v} = load i64, ptr {slot}"));
                let p = self.t();
                self.line(format!("{p} = getelementptr inbounds i64, ptr %caps, i64 {k}"));
                self.line(format!("store i64 {v}, ptr {p}"));
            }
        }
        self.line(format!("br label %{out}"));
        self.at(&out);
        let s3 = self.t();
        self.line(format!("{s3} = load i64, ptr %start"));
        self.line(format!("ret i64 {s3}"));

        self.at(&next);
        if anchored {
            self.line("br label %nomatch");
        } else {
            let s = self.t();
            self.line(format!("{s} = load i64, ptr %start"));
            let done = self.t();
            self.line(format!("{done} = icmp sge i64 {s}, %len"));
            self.line(format!("br i1 {done}, label %nomatch, label %advance"));
            self.at("advance");
            let w = self.width_at(&s);
            let n = self.t();
            self.line(format!("{n} = add i64 {s}, {w}"));
            self.line(format!("store i64 {n}, ptr %start"));
            self.line("br label %attempt");
        }
        self.at("nomatch");
        self.line("ret i64 -1");
        if self.astral {
            self.at("astral");
            let call = lre_call(self.re, sym, "%astral.at");
            self.line(call);
            self.line("ret i64 %astral.at");
        }

        let body = std::mem::take(&mut self.body);
        let mut slots = String::new();
        for name in std::mem::take(&mut self.slots) {
            let _ = writeln!(slots, "  {name} = alloca i64");
        }
        // What a `test` calls. The flatten, the length and the matcher are all
        // in this module, so the whole thing inlines into the caller and what
        // is left is the compare loop: going through a runtime helper and a
        // pointer instead cost eight nanoseconds a call, which was the whole
        // margin over bun.
        let wrapper = format!(
            "\ndefine internal i1 @{sym}.test(ptr noundef %s) #0 {{\nentry:\n  \
             %d = call ptr @ts_str_flatten(ptr %s)\n  \
             %n = call i64 @ts_str_bytes(ptr %s)\n  \
             %at = call i64 @{sym}(ptr %d, i64 %n, i64 0, ptr null)\n  \
             %ok = icmp sge i64 %at, 0\n  ret i1 %ok\n}}\n"
        );
        let globals = if self.astral { lre_globals(self.re, sym) } else { String::new() };
        format!(
            "{globals}\ndefine internal i64 @{sym}(ptr noundef %d, i64 %len, i64 %from, \
             ptr %caps) #0 {{\nentry:\n{slots}  br label %top\ntop:\n{body}}}\n{wrapper}"
        )
    }

    /// How many bytes the character at this position takes, from its leading
    /// byte. The subject is valid UTF-8, so the leading byte says the length.
    fn width_at(&mut self, pos: &str) -> String {
        let bp = self.t();
        self.line(format!("{bp} = getelementptr inbounds i8, ptr %d, i64 {pos}"));
        let b = self.t();
        self.line(format!("{b} = load i8, ptr {bp}"));
        let z = self.t();
        self.line(format!("{z} = zext i8 {b} to i64"));
        let one = self.t();
        self.line(format!("{one} = icmp ult i64 {z}, 128"));
        let two = self.t();
        self.line(format!("{two} = icmp ult i64 {z}, 224"));
        let three = self.t();
        self.line(format!("{three} = icmp ult i64 {z}, 240"));
        let a = self.t();
        self.line(format!("{a} = select i1 {three}, i64 3, i64 4"));
        let b2 = self.t();
        self.line(format!("{b2} = select i1 {two}, i64 2, i64 {a}"));
        let w = self.t();
        self.line(format!("{w} = select i1 {one}, i64 1, i64 {b2}"));
        w
    }
}

/// One step in a CPS regex sequence: either a pattern node or closing a
/// capture group. Keeping group close in the same step slice lets a
/// quantifier inside the group backtrack when what follows the group fails.
#[derive(Clone, Copy)]
enum Step<'a> {
    Node(&'a Node),
    CloseGroup(u32),
}

impl Gen<'_> {
    /// The rest of a sequence from `i`, jumping to `ok` when it all matches.
    fn seq(&mut self, steps: &[Step<'_>], i: usize, ok: &str, fail: &str) {
        let Some(&step) = steps.get(i) else {
            self.line(format!("br label %{ok}"));
            return;
        };
        match step {
            Step::CloseGroup(g) => {
                let e = self.t();
                self.line(format!("{e} = load i64, ptr %p"));
                self.line(format!("store i64 {e}, ptr %g{g}e"));
                self.seq(steps, i + 1, ok, fail);
            }
            Step::Node(node) => match node {
                Node::Class(set) => {
                    let pass = self.l("cls");
                    self.class(set, &pass, fail);
                    self.at(&pass);
                    self.seq(steps, i + 1, ok, fail);
                }
                Node::Start => {
                    self.assert_start(fail);
                    self.seq(steps, i + 1, ok, fail);
                }
                Node::End => {
                    self.assert_end(fail);
                    self.seq(steps, i + 1, ok, fail);
                }
                Node::Boundary(want) => {
                    self.boundary(*want, fail);
                    self.seq(steps, i + 1, ok, fail);
                }
                Node::Repeat { of, min, max, greedy } => {
                    self.repeat(of, *min, *max, *greedy, steps, i, ok, fail);
                }
                Node::Group { index, alts } => {
                    self.group(*index, alts, steps, i, ok, fail);
                }
            },
        }
    }
}

impl Gen<'_> {
    /// One character against a set, advancing the position when it passes.
    ///
    /// The ASCII path is the whole of it for most patterns: one byte, a chain
    /// of compares the optimiser folds, and an increment. A byte the leading
    /// bit is set on is a character that needs decoding, and only a set that
    /// mentions something above 127, or a negated one, can say anything about
    /// it at all.
    fn class(&mut self, set: &Set, ok: &str, fail: &str) {
        let p0 = self.t();
        self.line(format!("{p0} = load i64, ptr %p"));
        let over = self.t();
        self.line(format!("{over} = icmp sge i64 {p0}, %len"));
        let live = self.l("chr");
        self.line(format!("br i1 {over}, label %{fail}, label %{live}"));
        self.at(&live);
        let bp = self.t();
        self.line(format!("{bp} = getelementptr inbounds i8, ptr %d, i64 {p0}"));
        let b = self.t();
        self.line(format!("{b} = load i8, ptr {bp}"));
        let z = self.t();
        self.line(format!("{z} = zext i8 {b} to i64"));

        // A range across 128 is two: its ASCII part tested on the byte and
        // the rest on the decoded character. Filed whole on the wide side,
        // `[^\u0021-\u00ff]` matched every printable ASCII character.
        let mut ascii: Ranges = Vec::new();
        let mut wide: Ranges = Vec::new();
        for &(a, b) in &set.ranges {
            if a < 128 {
                ascii.push((a, b.min(127)));
            }
            if b >= 128 {
                wide.push((a.max(128), b));
            }
        }
        let asc = self.l("asc");
        let wid = self.l("wide");
        let is_asc = self.t();
        self.line(format!("{is_asc} = icmp ult i64 {z}, 128"));
        self.line(format!("br i1 {is_asc}, label %{asc}, label %{wid}"));

        // A character below 128 is its own byte, so the test is on the byte.
        self.at(&asc);
        let hit = self.ranges_test(&z, &ascii);
        let take = self.l("take");
        let (yes, no) = if set.negated { (fail, take.as_str()) } else { (take.as_str(), fail) };
        self.line(format!("br i1 {hit}, label %{yes}, label %{no}"));
        self.at(&take);
        let n = self.t();
        self.line(format!("{n} = add i64 {p0}, 1"));
        self.line(format!("store i64 {n}, ptr %p"));
        self.line(format!("br label %{ok}"));

        // Anything above it has to be decoded before a range can be compared
        // against it, and only a set that reaches up there needs to.
        self.at(&wid);
        if wide.is_empty() && !set.negated {
            self.line(format!("br label %{fail}"));
            return;
        }
        let packed = self.t();
        self.line(format!("{packed} = call i64 @ts_re_cp(ptr {bp}, i64 %len, i64 {p0})"));
        let cp = self.t();
        self.line(format!("{cp} = lshr i64 {packed}, 3"));
        let w = self.t();
        self.line(format!("{w} = and i64 {packed}, 7"));
        self.astral = true;
        let four = self.t();
        self.line(format!("{four} = icmp eq i64 {w}, 4"));
        let bmp = self.l("bmp");
        self.line(format!("br i1 {four}, label %astral, label %{bmp}"));
        self.at(&bmp);
        let whit = self.ranges_test(&cp, &wide);
        let wtake = self.l("wtake");
        let (wyes, wno) =
            if set.negated { (fail, wtake.as_str()) } else { (wtake.as_str(), fail) };
        self.line(format!("br i1 {whit}, label %{wyes}, label %{wno}"));
        self.at(&wtake);
        let wn = self.t();
        self.line(format!("{wn} = add i64 {p0}, {w}"));
        self.line(format!("store i64 {wn}, ptr %p"));
        self.line(format!("br label %{ok}"));
    }

    /// Whether a value falls in any of these ranges, as one `i1`.
    fn ranges_test(&mut self, v: &str, ranges: &[(u32, u32)]) -> String {
        if ranges.is_empty() {
            return "false".to_string();
        }
        let mut acc: Option<String> = None;
        for (a, b) in ranges {
            let one = if a == b {
                let t = self.t();
                self.line(format!("{t} = icmp eq i64 {v}, {a}"));
                t
            } else {
                // One unsigned compare rather than two: `v - a < b - a + 1`
                // wraps for anything below `a`, which is the test.
                let off = self.t();
                self.line(format!("{off} = sub i64 {v}, {a}"));
                let t = self.t();
                self.line(format!("{t} = icmp ule i64 {off}, {}", b - a));
                t
            };
            acc = Some(match acc {
                None => one,
                Some(prev) => {
                    let t = self.t();
                    self.line(format!("{t} = or i1 {prev}, {one}"));
                    t
                }
            });
        }
        acc.expect("a range")
    }

    /// `^`: the subject's start, or just after a line break under `m`.
    fn assert_start(&mut self, fail: &str) {
        let p0 = self.t();
        self.line(format!("{p0} = load i64, ptr %p"));
        let at0 = self.t();
        self.line(format!("{at0} = icmp eq i64 {p0}, 0"));
        let ok = self.l("bol");
        if !self.re.flags.multiline {
            self.line(format!("br i1 {at0}, label %{ok}, label %{fail}"));
            self.at(&ok);
            return;
        }
        let look = self.l("bolm");
        self.line(format!("br i1 {at0}, label %{ok}, label %{look}"));
        self.at(&look);
        let prev = self.t();
        self.line(format!("{prev} = sub i64 {p0}, 1"));
        let bp = self.t();
        self.line(format!("{bp} = getelementptr inbounds i8, ptr %d, i64 {prev}"));
        let b = self.t();
        self.line(format!("{b} = load i8, ptr {bp}"));
        let nl = self.t();
        self.line(format!("{nl} = icmp eq i8 {b}, 10"));
        let cr = self.t();
        self.line(format!("{cr} = icmp eq i8 {b}, 13"));
        let any = self.t();
        self.line(format!("{any} = or i1 {nl}, {cr}"));
        self.line(format!("br i1 {any}, label %{ok}, label %{fail}"));
        self.at(&ok);
    }

    /// `$`: the subject's end, or just before a line break under `m`.
    fn assert_end(&mut self, fail: &str) {
        let p0 = self.t();
        self.line(format!("{p0} = load i64, ptr %p"));
        let atend = self.t();
        self.line(format!("{atend} = icmp eq i64 {p0}, %len"));
        let ok = self.l("eol");
        if !self.re.flags.multiline {
            self.line(format!("br i1 {atend}, label %{ok}, label %{fail}"));
            self.at(&ok);
            return;
        }
        let look = self.l("eolm");
        self.line(format!("br i1 {atend}, label %{ok}, label %{look}"));
        self.at(&look);
        let bp = self.t();
        self.line(format!("{bp} = getelementptr inbounds i8, ptr %d, i64 {p0}"));
        let b = self.t();
        self.line(format!("{b} = load i8, ptr {bp}"));
        let nl = self.t();
        self.line(format!("{nl} = icmp eq i8 {b}, 10"));
        let cr = self.t();
        self.line(format!("{cr} = icmp eq i8 {b}, 13"));
        let any = self.t();
        self.line(format!("{any} = or i1 {nl}, {cr}"));
        self.line(format!("br i1 {any}, label %{ok}, label %{fail}"));
        self.at(&ok);
    }

    /// `\b` and `\B`: whether the two sides of this position differ in being
    /// word characters. Both ends of the subject count as not-a-word.
    fn boundary(&mut self, want: bool, fail: &str) {
        let p0 = self.t();
        self.line(format!("{p0} = load i64, ptr %p"));
        let before = self.word_at(&format!("sub i64 {p0}, 1"), true);
        let after = self.word_at(&format!("add i64 {p0}, 0"), false);
        let diff = self.t();
        self.line(format!("{diff} = xor i1 {before}, {after}"));
        let ok = self.l("bnd");
        let (yes, no) = if want { (ok.as_str(), fail) } else { (fail, ok.as_str()) };
        self.line(format!("br i1 {diff}, label %{yes}, label %{no}"));
        self.at(&ok);
    }

    /// Whether the byte at an offset is a word character, answering false when
    /// the offset is outside the subject.
    fn word_at(&mut self, expr: &str, backwards: bool) -> String {
        let at = self.t();
        self.line(format!("{at} = {expr}"));
        let lo = self.t();
        self.line(format!("{lo} = icmp sge i64 {at}, 0"));
        let hi = self.t();
        self.line(format!("{hi} = icmp slt i64 {at}, %len"));
        let inside = self.t();
        self.line(format!("{inside} = and i1 {lo}, {hi}"));
        // Reading outside the subject is what the guard is for, so the address
        // is clamped rather than branched on: a load of the first byte is
        // always in bounds and the select throws the answer away.
        let safe = self.t();
        self.line(format!("{safe} = select i1 {inside}, i64 {at}, i64 0"));
        let bp = self.t();
        self.line(format!("{bp} = getelementptr inbounds i8, ptr %d, i64 {safe}"));
        let b = self.t();
        self.line(format!("{b} = load i8, ptr {bp}"));
        let z = self.t();
        self.line(format!("{z} = zext i8 {b} to i64"));
        let word = self.ranges_test(
            &z,
            &[
                ('a' as u32, 'z' as u32),
                ('A' as u32, 'Z' as u32),
                ('0' as u32, '9' as u32),
                ('_' as u32, '_' as u32),
            ],
        );
        let out = self.t();
        self.line(format!("{out} = and i1 {inside}, {word}"));
        let _ = backwards;
        out
    }
}

impl Gen<'_> {
    /// A count over one character: consume as many as the bounds allow, then
    /// try what follows, giving one back each time it does not.
    ///
    /// This is why the subset is what it is. There is no stack, so the only
    /// thing that can be reconsidered is how many characters one atom took,
    /// and that is a number in a slot. What follows is emitted inside the loop,
    /// once, so nesting two counts nests two loops rather than duplicating
    /// anything.
    fn repeat(
        &mut self,
        of: &Set,
        min: u32,
        max: Option<u32>,
        greedy: bool,
        steps: &[Step<'_>],
        i: usize,
        ok: &str,
        fail: &str,
    ) {
        let id = self.l("rep");
        let n = format!("%n_{id}");
        let base = format!("%b_{id}");
        let cur = format!("%c_{id}");
        for name in [&n, &base, &cur] {
            self.slot(name);
        }
        let p0 = self.t();
        self.line(format!("{p0} = load i64, ptr %p"));
        self.line(format!("store i64 {p0}, ptr {base}"));

        // How many the atom takes from here, up to the ceiling.
        let count = format!("count{id}");
        let more = format!("more{id}");
        let stop = format!("stop{id}");
        self.line(format!("store i64 0, ptr {n}"));
        self.line(format!("br label %{count}"));
        self.at(&count);
        if let Some(m) = max {
            let k = self.t();
            self.line(format!("{k} = load i64, ptr {n}"));
            let full = self.t();
            self.line(format!("{full} = icmp sge i64 {k}, {m}"));
            self.line(format!("br i1 {full}, label %{stop}, label %{more}"));
            self.at(&more);
        } else {
            self.line(format!("br label %{more}"));
            self.at(&more);
        }
        let took = self.l("took");
        self.class(of, &took, &stop);
        self.at(&took);
        let k = self.t();
        self.line(format!("{k} = load i64, ptr {n}"));
        let k1 = self.t();
        self.line(format!("{k1} = add i64 {k}, 1"));
        self.line(format!("store i64 {k1}, ptr {n}"));
        self.line(format!("br label %{count}"));

        self.at(&stop);
        let min_text = min.to_string();
        let total = self.t();
        self.line(format!("{total} = load i64, ptr {n}"));
        let short = self.t();
        self.line(format!("{short} = icmp slt i64 {total}, {min}"));
        let enough = self.l("enough");
        self.line(format!("br i1 {short}, label %{fail}, label %{enough}"));
        self.at(&enough);
        // Greedy starts from the longest run and gives back; lazy starts from
        // the shortest and takes more. Either way the number in the slot is
        // what the next attempt uses.
        let from = if greedy { &total } else { &min_text };
        self.line(format!("store i64 {from}, ptr {cur}"));

        let attempt = format!("try{id}");
        let backoff = format!("back{id}");
        self.line(format!("br label %{attempt}"));
        self.at(&attempt);
        // Where the position is after that many characters. The atom may be
        // more than one byte wide, so this walks rather than multiplying,
        // which for a set that is entirely ASCII the optimiser turns back into
        // an addition.
        let want = self.t();
        self.line(format!("{want} = load i64, ptr {cur}"));
        let b0 = self.t();
        self.line(format!("{b0} = load i64, ptr {base}"));
        if of.is_ascii() {
            let at = self.t();
            self.line(format!("{at} = add i64 {b0}, {want}"));
            self.line(format!("store i64 {at}, ptr %p"));
        } else {
            let step = format!("step{id}");
            let done = format!("walked{id}");
            let seen = format!("%s_{id}");
            self.slot(&seen);
            self.line(format!("store i64 0, ptr {seen}"));
            self.line(format!("store i64 {b0}, ptr %p"));
            self.line(format!("br label %{step}"));
            self.at(&step);
            let sn = self.t();
            self.line(format!("{sn} = load i64, ptr {seen}"));
            let at_end = self.t();
            self.line(format!("{at_end} = icmp sge i64 {sn}, {want}"));
            let go = self.l("walk");
            self.line(format!("br i1 {at_end}, label %{done}, label %{go}"));
            self.at(&go);
            let here = self.t();
            self.line(format!("{here} = load i64, ptr %p"));
            let w = self.width_at(&here);
            let nx = self.t();
            self.line(format!("{nx} = add i64 {here}, {w}"));
            self.line(format!("store i64 {nx}, ptr %p"));
            let sn1 = self.t();
            self.line(format!("{sn1} = add i64 {sn}, 1"));
            self.line(format!("store i64 {sn1}, ptr {seen}"));
            self.line(format!("br label %{step}"));
            self.at(&done);
        }
        self.seq(steps, i + 1, ok, &backoff);

        self.at(&backoff);
        let c = self.t();
        self.line(format!("{c} = load i64, ptr {cur}"));
        let (edge, next) = if greedy {
            let done = self.t();
            self.line(format!("{done} = icmp sle i64 {c}, {min}"));
            let nx = self.t();
            self.line(format!("{nx} = sub i64 {c}, 1"));
            (done, nx)
        } else {
            let done = self.t();
            self.line(format!("{done} = icmp sge i64 {c}, {total}"));
            let nx = self.t();
            self.line(format!("{nx} = add i64 {c}, 1"));
            (done, nx)
        };
        let again = self.l("again");
        self.line(format!("br i1 {edge}, label %{fail}, label %{again}"));
        self.at(&again);
        self.line(format!("store i64 {next}, ptr {cur}"));
        self.line(format!("br label %{attempt}"));
    }

    /// `(...)`. Each alternative is tried where the group began, and what
    /// follows the group is emitted inside each one.
    fn group(
        &mut self,
        index: Option<u32>,
        alts: &[Vec<Node>],
        steps: &[Step<'_>],
        i: usize,
        ok: &str,
        fail: &str,
    ) {
        let id = self.l("grp");
        let saved = format!("%v_{id}");
        self.slot(&saved);
        let p0 = self.t();
        self.line(format!("{p0} = load i64, ptr %p"));
        self.line(format!("store i64 {p0}, ptr {saved}"));
        // Every group this alternation contains, so a branch that fails can put
        // them back the way trying it found them.
        let mut inner = Vec::new();
        group_ids(alts, &mut inner);

        let tail = if i + 1 < steps.len() { &steps[i + 1..] } else { &[] };
        for (k, alt) in alts.iter().enumerate() {
            let next =
                if k + 1 == alts.len() { fail.to_string() } else { format!("alt{id}_{k}") };
            if let Some(g) = index {
                let s = self.t();
                self.line(format!("{s} = load i64, ptr {saved}"));
                self.line(format!("store i64 {s}, ptr %g{g}s"));
            }
            let mut combined = Vec::with_capacity(alt.len() + usize::from(index.is_some()) + tail.len());
            combined.extend(alt.iter().map(Step::Node));
            if let Some(g) = index {
                combined.push(Step::CloseGroup(g));
            }
            combined.extend_from_slice(tail);
            self.seq(&combined, 0, ok, &next);
            if k + 1 != alts.len() {
                self.at(&next);
                let s = self.t();
                self.line(format!("{s} = load i64, ptr {saved}"));
                self.line(format!("store i64 {s}, ptr %p"));
                // A branch that failed took no part in the match, so neither
                // did anything it captured. The position was already being put
                // back and the groups were not, so `/a(b)(z)|a(b)/` against
                // "ab" reported group one as `b`: set by the branch that did
                // not match, and never cleared. Nothing saw it while `exec` was
                // refused and `$1` reached only a pattern without alternation.
                for g in &inner {
                    self.line(format!("store i64 -1, ptr %g{g}s"));
                    self.line(format!("store i64 -1, ptr %g{g}e"));
                }
            }
        }
    }
}
