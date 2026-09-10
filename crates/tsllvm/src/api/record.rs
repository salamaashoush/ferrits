//! The record shapes the runtime lays out, and the one condition that makes
//! that sound.
//!
//! A shape is not a type the runtime has ever been able to build, and the
//! reason given for that was too broad. What the runtime cannot lay out is a
//! shape that is generic: `Promise.allSettled` answers `{ status, value: T }`
//! where `T` is whatever was passed at the call, and its representation is a
//! decision the compiler makes per call site, so C has nothing to write into
//! the second slot. That is why its objects are built by an emitted loop.
//!
//! A record here is the opposite case. Its fields are fixed, they are the same
//! for every program, and the layout is therefore known before any program is
//! read. `{ address: string, family: number }` is sixteen bytes holding a
//! pointer and a double, always, and `ts_alloc` plus two stores is the whole of
//! building one. What the runtime never has to know is the shape's identity:
//! the id is interning order and varies per program, so the counting
//! operations travel as an argument, emitted by the compiler at the call
//! through `Arg::Ops`. The runtime is handed a table and a size and writes
//! fields; it never names a shape.
//!
//! Each record is written in **node's enumeration order**, which is not a
//! matter of taste: `intern_shape` takes the key order from the order the
//! fields arrive in, and that is what `JSON.stringify` and `console.log` print.
//! `{ address, family }` in the other order would be a divergence in both.
//!
//! Two conditions make the layout sound, and `abi-check` holds both.
//!
//! **The order in memory is alphabetical and is not the order written here.**
//! Two object literals with their keys in different orders have to share one
//! set of offsets, so the fields are sorted by name for layout and kept as
//! written for enumeration. Writing the C struct in declaration order is the
//! mistake this sentence exists to stop, and it is silent memory corruption
//! rather than a build failure, which is why the check compares the two rather
//! than trusting either.
//!
//! **Every field is `Repr::F64`.** Representation selection may hold a
//! `number` as an integer, and a field it decided that way would be eight
//! bytes of `i64` where C wrote a `double`. Pinning it here is what keeps the
//! layout a function of the field list alone.

use super::*;
use crate::infer::Field;
use crate::ty::Repr;

pub struct Record {
    /// The C struct is this name with `TsRec` in front of it, which is what
    /// `abi-check` looks for.
    pub name: &'static str,
    /// In node's enumeration order, which is what `JSON.stringify` and
    /// `console.log` print. The layout is alphabetical whatever this says.
    pub fields: fn() -> Vec<Field>,
}

macro_rules! records {
    ($($name:ident { $($f:ident : $t:tt),* $(,)? })*) => {
        pub static RECORDS: &[Record] = &[
            $(
                Record {
                    name: stringify!($name),
                    fields: || vec![$(Field {
                        optional: false,
                        name: stringify!($f).into(),
                        ty: t!(&Ty::Void, $t),
                        // Every field but a boolean is a pointer or a double,
                        // and a boolean is neither: read back at `Repr::F64` a
                        // `1.0` is the bits `3ff0000000000000`, whose low bit
                        // is clear, so `isWordLike` answered false for every
                        // word until this said which representation it is.
                        repr: if matches!(t!(&Ty::Void, $t), Ty::Bool) {
                            Repr::Int
                        } else {
                            Repr::F64
                        },
                    }),*],
                },
            )*
        ];
    };
}

records! {
    // One segment of `Intl.Segmenter`, whose two shapes are node's two:
    // `isWordLike` is a property of a word segment and is absent under the
    // other granularities rather than false, so a record carrying it always
    // would print a key node does not have. The granularity is written at the
    // call, so which of the two a `segment` answers is settled while compiling.
    Segment { segment: Str, index: Num, input: Str }
    WordSegment { segment: Str, index: Num, input: Str, isWordLike: Bool }

    // One piece of what an `Intl` surface formatted, which is node's own
    // `{ type, value }` and is one record for three of them: a number's
    // `integer` and `group`, a list's `element`, and a date's `month` and the
    // literals between them are the same pair of strings under different
    // names. `Intl.RelativeTimeFormat` is the surface it cannot serve, node
    // giving a numeric part a third key naming the unit and a literal part
    // none. The two orders agree, node enumerating it as written and the
    // layout sorting to the same.
    IntlPart { type: Str, value: Str }

    // The same with the third key a range carries, which says which half of it
    // a piece came from. Its own record because the two orders differ here:
    // node enumerates `type, value, source` and the layout sorts `source`
    // first, which is the mistake `abi-check` exists to catch.
    IntlRangePart { type: Str, value: Str, source: Str }

    // The same with a third key that is on some pieces and not on others.
    // `Intl.RelativeTimeFormat.formatToParts` names the unit on the number and
    // leaves the key off the text around it, which `Object.keys` shows and a
    // null could not: an optional field is what gives a layout its presence
    // word, and the runtime clears that bit rather than storing a null. The
    // `unit` is the singular name the call passed, not the plural the text
    // may carry.
    IntlRelativePart { type: Str, value: Str, unit: (Opt<Str>) }

    // What `setFromBase64` and `setFromHex` answer: how much of the input was
    // consumed and how many bytes reached the receiver. The two orders agree
    // here, node enumerating it as `read, written` and the layout sorting to
    // the same, which is not something to rely on and is why `abi-check`
    // compares them anyway.
    Transcoded { read: Num, written: Num }

    // What `dns.lookup` answers: one address and which family it is in. Node's
    // `family` is 4 or 6 rather than the platform's `AF_INET`, and 0 where the
    // request did not constrain it.
    LookupAddress { address: Str, family: Num }

    // What `lookupService` answers, which is `getnameinfo` rather than
    // anything the resolver does: an address and a port back to a name and a
    // service. The service is a string even where it is a number, because
    // that is what the platform's tables answer for a port with no name.
    ServiceName { hostname: Str, service: Str }

    // What `server.address()` and `socket.address()` answer. `family` is
    // `"IPv4"` or `"IPv6"` here and a number in `LookupAddress`, which is
    // node's inconsistency rather than this one's and is why they are two
    // records rather than one.
    AddressInfo { address: Str, family: Str, port: Num }

    // The second argument a `dgram` `message` listener is handed. Node calls
    // it `rinfo`, and `size` is the datagram's length, which is also
    // `msg.length`: node reports both and so does this.
    RemoteInfo { address: Str, family: Str, port: Num, size: Num }

    // `resolveMx`. Node's own documentation says this is `{ priority,
    // exchange }` and node 26 answers a `type` as well, in all three of its
    // APIs. What it answers is the contract, so the field is here; reading the
    // documentation rather than the answer would have produced a record that
    // stringifies differently from node's.
    Mx { exchange: Str, priority: Num, type: Str }

    // `resolveSrv`, and the one whose two orders differ: enumeration is
    // `name, port, priority, weight, type` and the layout is alphabetical, so
    // `type` sits between `priority` and `weight` in memory and last in every
    // printing. Writing the C struct in the order below is the mistake
    // `abi-check` exists to catch.
    Srv { name: Str, port: Num, priority: Num, weight: Num, type: Str }

    // What `statfsSync` answers about the filesystem a path is on. Eight
    // numbers, in node's order, which is `statvfs`'s own except that `type` is
    // first: node reports the filesystem's magic number under a name POSIX
    // does not have, and it is the field a program actually looks at.
    //
    // `bigint: true` answers the same eight as `BigInt`, which is a second
    // record rather than a flag on this one and is refused by name.
    StatFs {
        type: Num,
        bsize: Num,
        frsize: Num,
        blocks: Num,
        bfree: Num,
        bavail: Num,
        files: Num,
        ffree: Num,
    }

    // What `performance.eventLoopUtilization` answers: how long the loop has
    // been busy, how long it has been waiting, and the first over their sum.
    // `utilization` is NaN over a span of nothing, which is node's answer for
    // a reading taken against itself.
    Elu { idle: Num, active: Num, utilization: Num }

    // What `path.parse` answers. Every member is a string and an absent one
    // is empty rather than missing, which is node's own shape: `parse("x")`
    // answers `{ root: '', dir: '', base: 'x', ext: '', name: 'x' }` and
    // `console.log` prints all five.
    ParsedPath { root: Str, dir: Str, base: Str, ext: Str, name: Str }

    // What `os.cpus()` answers one of per core, and the times it holds. Two
    // records rather than one because node's shape is nested, and the printing
    // is what settles that: `console.log` writes `times: { user: ... }` and a
    // flattened version would write five more fields at the top level.
    CpuTimes { user: Num, nice: Num, sys: Num, idle: Num, irq: Num }
    CpuInfo { model: Str, speed: Num, times: (Rec<CpuTimes>) }

    // What `subtle.generateKey` answers for the algorithms that have two
    // halves. Node enumerates `publicKey` first and bun the other way round,
    // which is a divergence between the engines rather than one here; node's
    // is the order kept.
    CryptoKeyPair { publicKey: CryptoKey, privateKey: CryptoKey }

    // The same two pointers as `CryptoKeyPair` and a different pair of types:
    // `crypto.generateKeyPairSync` hands out node's `KeyObject` where
    // `subtle.generateKey` hands out a `CryptoKey`. One layout each, because a
    // record is found by its name and the surface over the two differs.
    KeyObjectPair { publicKey: KeyObject, privateKey: KeyObject }

    // `process.memoryUsage()`. `heapTotal` and `heapUsed` are the allocator's
    // rather than an engine's, and `external` and `arrayBuffers` are zero
    // because there is nothing outside that heap to count: node reports what
    // V8 holds beside its own, and every byte here is in the one number.
    MemoryUsage { rss: Num, heapTotal: Num, heapUsed: Num, external: Num, arrayBuffers: Num }

    // What `tsllvm:pty`'s `open` answers: the descriptor to read and write,
    // and the child to watch. Two numbers rather than a type of its own, which
    // would be a row in `ty::BUILTINS` and five exhaustive matches to carry a
    // pair a record already holds.
    PtySession { fd: Num, pid: Num }

    // `process.cpuUsage()`, in microseconds, which is node's unit and not the
    // seconds `getrusage` reports.
    CpuUsage { user: Num, system: Num }

    // `process.resourceUsage()`, which is `getrusage` under node's names.
    ResourceUsage {
        userCPUTime: Num, systemCPUTime: Num, maxRSS: Num, sharedMemorySize: Num,
        unsharedDataSize: Num, unsharedStackSize: Num, minorPageFault: Num,
        majorPageFault: Num, swappedOut: Num, fsRead: Num, fsWrite: Num,
        ipcSent: Num, ipcReceived: Num, signalsCount: Num,
        voluntaryContextSwitches: Num, involuntaryContextSwitches: Num,
    }

    // `os.userInfo()`. `shell` is `string | null` because that is what node
    // answers on a platform without one, and `@types/node` says so; on the
    // platforms this compiles for it is always a string.
    UserInfo { uid: Num, gid: Num, username: Str, homedir: Str, shell: (Null<Str>) }

    // What `tsllvm:tui`'s `pollEvent` answers. Not node's, so nothing pins the
    // order but the printing this compiler does: `type` first is what a reader
    // of `console.log(e)` wants to see.
    //
    // `mods` is a bitmask rather than three booleans because a record holds
    // `Str`, `Num` and `Opt<Str>` and nothing else; `lib/@tsllvm/tui/` is where it
    // becomes `ctrl`, `alt` and `shift`. For a key event `x` and `y` are zero
    // and for a resize so is everything but `type`: the new size is what
    // `width()` and `height()` answer, which termbox has already updated.
    TuiEvent { type: Str, name: Str, ch: Str, mods: Num, button: Str, x: Num, y: Num }

    // What a `FileHandle`'s positioned four answer: the count, and the buffer
    // the bytes went into or came out of. Node hands back the caller's own
    // object rather than a copy, so `(await fh.read(b, 0, 8, 0)).buffer === b`.
    //
    // Five records for four members because the field names differ with the
    // direction and the plural differs with the call, and `write` of a string
    // answers the string it wrote. A record is found by its name, so each
    // spelling is one of its own.
    // What `TextEncoder.encodeInto` answers: how much of the source was
    // consumed, in UTF-16 code units, and how many bytes went out.
    EncodeInto { read: Num, written: Num }

    FhRead { bytesRead: Num, buffer: Buffer }
    FhReadv { bytesRead: Num, buffers: [Buffer] }
    FhWrite { bytesWritten: Num, buffer: Buffer }
    FhWriteText { bytesWritten: Num, buffer: Str }
    FhWritev { bytesWritten: Num, buffers: [Buffer] }

    // `resolveSoa`, which answers one record rather than an array of them.
    //
    // `type` is here and is always `undefined`, which is not a guess: node's
    // `Object.keys` lists it and `console.log` prints `type: undefined` where
    // `JSON.stringify` omits it. `Mx` and `Srv` carry the string. That is
    // node's inconsistency rather than this one's, and leaving the field out
    // would have diverged in exactly the one printing that shows it.
    Soa {
        nsname: Str, hostmaster: Str, serial: Num, refresh: Num, retry: Num,
        expire: Num, minttl: Num, type: (Opt<Str>),
    }

    // What `StatementSync.columns` answers, one per result column. Four of the
    // five are null for a column that is an expression rather than a table's,
    // which is what `sqlite3_column_origin_name` and the three beside it say.
    StatementColumn {
        column: (Null<Str>), database: (Null<Str>), name: Str,
        table: (Null<Str>), type: (Null<Str>),
    }
}

/// Every record, checked against the C struct of the same name.
///
/// The two halves describe the same bytes and neither reads the other, which
/// is the situation `SHARED_LAYOUTS` exists for one rung down. What differs is
/// that this side computes its answer rather than declaring it: the layout is
/// a function of the field list, so there is nothing here to get out of step
/// with the table above, only with the C.
pub fn check(runtime_ir: &str) -> Vec<String> {
    let mut problems = Vec::new();
    for r in RECORDS {
        let ours = match layout(r) {
            Ok(l) => l,
            Err(e) => {
                problems.push(e);
                continue;
            }
        };
        let want = format!("%struct.TsRec{} = type ", r.name);
        match runtime_ir.lines().find_map(|l| l.trim().strip_prefix(&want)) {
            None => problems.push(format!(
                "the record `{}` has no `TsRec{}` in the runtime; a record the \
                 runtime cannot build is one nothing can answer",
                r.name, r.name
            )),
            Some(theirs) if theirs.trim() != ours => problems.push(format!(
                "record `{}` is {ours} in the compiler and {} in the runtime. The \
                 layout is alphabetical by field name, which is not the order \
                 `src/api/record.rs` writes them in",
                r.name,
                theirs.trim()
            )),
            _ => {}
        }
    }
    problems
}

pub fn count() -> usize {
    RECORDS.len()
}

/// The record a field's type names, where it names one.
///
/// `Rec<CpuTimes>` in the table is `Ty::Class("@rec CpuTimes")` until a
/// program is being checked: a shape's id is interning order, so the type
/// cannot be written in a `'static` table at all. The marker carries a space,
/// which no class name can, so nothing a program declares collides with one.
pub fn nested(t: &Ty) -> Option<&str> {
    let Ty::Class(n) = t else { return None };
    n.strip_prefix("@rec ")
}

/// The record as a type, interned into whatever shape table the program is
/// building. Every `ret_from` rule answering a record goes through this, so
/// there is one place the field list is read from.
///
/// A field naming another record is interned first, innermost outwards, so
/// `os.cpus()` answers `{ model, speed, times: { user, ... } }` with both
/// halves in the program's own shape table.
pub fn ty(r: &mut dyn Ret, name: &str) -> Result<Ty, String> {
    interned_layout(r, name, false)
}

/// The same, for a record standing for an object node made without a
/// prototype: `console.log` prints `[Object: null prototype]` in front of one,
/// and `columns()` answers a list of them.
///
/// Interned apart from the layout with
/// the same fields, which is what `Shape::null_proto` is for.
pub fn row_ty(r: &mut dyn Ret, name: &str) -> Result<Ty, String> {
    interned_layout(r, name, true)
}

fn interned_layout(r: &mut dyn Ret, name: &str, null_proto: bool) -> Result<Ty, String> {
    let Some(rec) = find(name) else {
        return Err(format!("there is no record named `{name}`"));
    };
    let mut fields = (rec.fields)();
    for f in &mut fields {
        let Some(inner) = nested(&f.ty).map(str::to_string) else { continue };
        f.ty = ty(r, &inner)?;
    }
    Ok(Ty::Shape(if null_proto { r.intern_row(fields) } else { r.intern_shape(fields) }))
}

/// The record's type in a program that has already been checked.
///
/// Interning is the checker's job and it has already run: the builder must
/// find the shape that was made rather than make a second one, because a
/// second one would have a different id and the values would not be the same
/// type. Matched on the field list, which is what interning keys on.
pub fn interned(shapes: &[crate::infer::Shape], name: &str) -> Option<Ty> {
    let rec = find(name)?;
    let mut want = layout_fields(rec);
    // Innermost first, for the same reason `ty` interns that way: a nested
    // field's type is the shape the checker made for it, so the outer one
    // cannot be matched until the inner one has been found.
    for f in &mut want {
        let Some(inner) = nested(&f.ty).map(str::to_string) else { continue };
        f.ty = interned(shapes, &inner)?;
    }
    shapes.iter().position(|sh| {
        sh.fields.len() == want.len()
            && sh.fields.iter().zip(&want).all(|(a, b)| a.name == b.name && a.ty == b.ty)
    })
    .map(|i| Ty::Shape(i as u32))
}

pub fn find(name: &str) -> Option<&'static Record> {
    RECORDS.iter().find(|r| r.name == name)
}

/// The fields in layout order, which is alphabetical by name and is not the
/// order they are declared in.
pub fn layout_fields(r: &Record) -> Vec<Field> {
    let mut fs = (r.fields)();
    fs.sort_by(|a, b| a.name.cmp(&b.name));
    fs
}

/// The LLVM type the emitter gives this record, computed from the field list
/// alone. `abi-check` compares it against the C struct of the same name.
///
/// `Err` names a field type a record may not hold. The set is deliberately
/// short: a record is a fixed layout the runtime writes by hand, and a field
/// whose width or counting is not obvious from its type is one the check
/// cannot speak for.
pub fn layout(r: &Record) -> Result<String, String> {
    let mut parts = Vec::new();
    for f in layout_fields(r) {
        parts.push(match &f.ty {
            Ty::Num => "double",
            // A boolean, which is the one field whose declared width and the
            // emitter's are not the same word. The shape the emitter lays out
            // holds an `i1`, and this says `i64` because that is what the C
            // side writes; the two agree where it counts, which is that the
            // field starts at the same offset and the record is the same size,
            // an `i1` in a struct taking a byte and the next pointer landing
            // on the same eight-byte boundary either way. What the C writes is
            // 1 or 0, so the byte the `i1` reads is the value.
            //
            // It has to be a boolean rather than a number because node prints
            // `true` for `isWordLike`, and it needed a representation of its
            // own because at `Repr::F64` a `1.0` is the bits
            // `3ff0000000000000`, whose low bit is clear.
            Ty::Bool => "i64",
            Ty::Str => "ptr",
            // A `string | undefined` is the string's pointer or a null one, so
            // it is the same slot and the same counting: the pair the compiler
            // emits for the shape releases a null without touching it. An
            // optional number is not this, being a double with a reserved NaN,
            // and is left out until something needs one.
            Ty::Opt(inner, _) if **inner == Ty::Str => "ptr",
            // Another record, which is a pointer to its own layout. The name
            // has to be one the table holds, or the C struct this is checked
            // against describes something nothing can build.
            t if nested(t).is_some_and(|n| find(n).is_some()) => "ptr",
            // A builtin object, which is a counted pointer like any other and
            // whose release comes from the one row that also holds its
            // surface. `CryptoKeyPair` is what wanted this: `generateKey`
            // answers two keys and node's shape is the object holding them.
            t if crate::ty::builtin(t).is_some() => "ptr",
            // The two ends of a port, which carry what crosses and so are not
            // in that table.
            Ty::Worker(..) | Ty::MessagePort(..) | Ty::MessageChannel(..) => "ptr",
            // An array, at any element type, and a typed array at any width.
            // Both are a `TsArray *` and both release through `ts_array_drop`,
            // which is one rule whatever they hold: the payload's own
            // operations travel on the array rather than in the layout.
            // `FileHandle.read` is what wanted this, node handing the caller's
            // own buffer back beside the count.
            Ty::Array(_) | Ty::TypedArray(_) => "ptr",
            other => {
                return Err(format!(
                    "`{}.{}` is a {other}, which a record may not hold: only a \
                     number, a string, an optional string, an array, a builtin \
                     object and another record have a width and a counting rule \
                     the C side can be checked against",
                    r.name, f.name
                ))
            }
        });
    }
    // The presence word, after the fields and for the reason `emit.rs` puts it
    // there: a record with a field that may be undefined records which of its
    // keys were written, so `Object.keys` can leave one out rather than answer
    // it as `undefined`. The runtime writes the word itself for those, this
    // being the one kind of record it builds a bit of rather than only slots.
    if crate::infer::tracks_presence(&layout_fields(r)) {
        parts.push("i32");
    }
    Ok(format!("{{ {} }}", parts.join(", ")))
}
