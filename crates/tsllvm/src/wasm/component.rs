//! A component, read where a program's `import` names one.
//!
//! A component is one core module or several, wrapped in a description of
//! how they are linked: which instance satisfies which import, which host
//! functions are lowered into core functions under the canonical ABI, and
//! what the whole thing exports. A preview 2 or 3 build of this compiler's
//! own output is one: `wasm-component-ld` wraps the program's module with a
//! shim whose table is filled in by a third module once the program's memory
//! exists, so that a lowered import can be handed the program's own
//! `cabi_realloc`.
//!
//! Everything an engine discovers when it instantiates one of these is a fact
//! of the file, so `link` settles it here: every core import is bound to a
//! symbol, every lowered host function is a thunk with a fixed signature
//! calling one runtime helper, and the linking modules are compiled beside
//! the program's own. Nothing of the component survives to run time.
//!
//! What is not built is refused by name and by byte offset, the same as a
//! core module: a resource the component defines itself, a nested component
//! with code of its own, the async canonical built-ins, and an import that
//! is not a `wasi:*` interface this runtime hosts.

use std::fmt::Write as _;

use super::parse::{self, Reader};
use super::*;

/// A component value type, with every index resolved.
///
/// Labels are dropped: the canonical ABI lays a record out by its fields'
/// order and types, and a variant by its cases', so a name is not part of
/// the shape.
#[derive(Clone, Debug, PartialEq)]
pub enum CTy {
    Bool,
    S8,
    U8,
    S16,
    U16,
    S32,
    U32,
    S64,
    U64,
    F32,
    F64,
    Char,
    String,
    List(Box<CTy>),
    FixedList(Box<CTy>, u32),
    Record(Vec<CTy>),
    Variant(Vec<Option<CTy>>),
    Tuple(Vec<CTy>),
    Flags(u32),
    Enum(u32),
    Option(Box<CTy>),
    Result(Option<Box<CTy>>, Option<Box<CTy>>),
    Own(u32),
    Borrow(u32),
    /// An abstract resource type, by its number in `Component::resources`.
    Resource(u32),
    /// The readable end of a stream or a future of `t`, which is what a
    /// parameter or a result of the type carries; `None` is the empty type.
    Stream(Option<Box<CTy>>),
    Future(Option<Box<CTy>>),
    ErrorContext,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CFuncTy {
    pub params: Vec<CTy>,
    pub result: Option<CTy>,
    /// An `async func`, which may block before answering; a plain one may
    /// not. Either may be lifted or lowered with the `async` option.
    pub is_async: bool,
}

/// What an instance type exports, which is the whole of what an import of
/// a `wasi:*` interface says about itself.
#[derive(Clone, Debug)]
pub enum IExport {
    Func(CFuncTy),
    Type(CTy),
}

#[derive(Clone, Debug, Default)]
pub struct IType {
    pub exports: Vec<(String, IExport)>,
}

/// One entry of the component's type index space.
#[derive(Clone, Debug)]
pub enum CDef {
    Val(CTy),
    Func(CFuncTy),
    Instance(IType),
}

/// A resource an import declares, and which interface declared it.
///
/// The interface is filled in when the `import` naming the instance type is
/// read, because the type is written before the import that gives it a name.
#[derive(Clone, Debug)]
pub struct ResourceInfo {
    pub name: String,
    pub iface: Option<String>,
}

/// The canonical options a lift or a lower carries.
#[derive(Clone, Debug, Default)]
pub struct Opts {
    pub memory: Option<u32>,
    pub realloc: Option<u32>,
    pub post_return: Option<u32>,
    pub is_async: bool,
    /// The function the async callback ABI calls with each event.
    pub callback: Option<u32>,
}

/// A canonical built-in other than a lift, a lower and the resource pair:
/// the async ABI's own core functions, each a thunk over the runtime.
#[derive(Clone, Debug)]
pub enum Builtin {
    BackpressureInc,
    BackpressureDec,
    TaskReturn { result: Option<CTy>, opts: Opts },
    TaskCancel,
    ContextGet(u32),
    ContextSet(u32),
    SubtaskCancel { is_async: bool },
    SubtaskDrop,
    StreamNew(CTy),
    StreamRead { ty: CTy, opts: Opts },
    StreamWrite { ty: CTy, opts: Opts },
    StreamCancelRead { ty: CTy, is_async: bool },
    StreamCancelWrite { ty: CTy, is_async: bool },
    StreamDropReadable(CTy),
    StreamDropWritable(CTy),
    FutureNew(CTy),
    FutureRead { ty: CTy, opts: Opts },
    FutureWrite { ty: CTy, opts: Opts },
    FutureCancelRead { ty: CTy, is_async: bool },
    FutureCancelWrite { ty: CTy, is_async: bool },
    FutureDropReadable(CTy),
    FutureDropWritable(CTy),
    ErrorContextNew(Opts),
    ErrorContextDebugMessage(Opts),
    ErrorContextDrop,
    WaitableSetNew,
    WaitableSetWait { memory: u32 },
    WaitableSetPoll { memory: u32 },
    WaitableSetDrop,
    WaitableJoin,
    ThreadYield,
}

/// One entry of the core function index space.
#[derive(Clone, Debug)]
pub enum CoreFn {
    /// An export of a core instance, by name.
    Export { inst: u32, name: String, offset: usize },
    /// A component function lowered under the canonical ABI.
    Lower { func: u32, opts: Opts, offset: usize },
    /// `canon resource.drop`.
    Drop { resource: u32, offset: usize },
    /// One of the async ABI's built-ins.
    Builtin { op: Builtin, offset: usize },
}

#[derive(Clone, Debug)]
pub struct CoreAlias {
    pub inst: u32,
    pub name: String,
    pub offset: usize,
}

#[derive(Clone, Debug)]
pub enum CoreInst {
    Instantiate { module: u32, args: Vec<(String, u32)>, offset: usize },
    Exports(Vec<(String, CoreSort, u32)>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoreSort {
    Func,
    Table,
    Memory,
    Global,
}

/// One entry of the component function index space.
#[derive(Clone, Debug)]
pub enum CFunc {
    /// A function of an imported `wasi:*` instance.
    Host { iface: String, name: String, ty: CFuncTy },
    /// A function a nested component takes as an argument.
    Param { name: String, ty: CFuncTy },
    /// A core function lifted into a component function.
    Lift { core: u32, ty: CFuncTy, opts: Opts, offset: usize },
}

#[derive(Clone, Debug)]
pub enum CInst {
    Import { name: String, ty: IType },
    Exports(Vec<(String, Sort, u32)>),
    Nested { component: u32, args: Vec<(String, Sort, u32)>, offset: usize },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sort {
    Func,
    Type,
    Instance,
}

/// A whole component, decoded, with every index space as the file built it.
#[derive(Clone, Debug, Default)]
pub struct Component {
    pub modules: Vec<Module>,
    pub components: Vec<Component>,
    pub core_instances: Vec<CoreInst>,
    pub core_funcs: Vec<CoreFn>,
    pub core_tables: Vec<CoreAlias>,
    pub core_memories: Vec<CoreAlias>,
    pub core_globals: Vec<CoreAlias>,
    pub instances: Vec<CInst>,
    pub funcs: Vec<CFunc>,
    pub types: Vec<CDef>,
    pub exports: Vec<(String, Sort, u32)>,
    pub resources: Vec<ResourceInfo>,
}

// ---------------------------------------------------------------- reading

/// The scopes a type may be aliased from: the enclosing components' type
/// spaces, innermost last.
type Outer<'a> = &'a [Vec<CDef>];

struct Cx<'a> {
    outer: Outer<'a>,
    resources: &'a mut Vec<ResourceInfo>,
}

/// Reads a whole component. The header has been read by the caller, which
/// is how it knew this was one.
pub fn parse_component(bytes: &[u8]) -> WResult<Component> {
    let mut resources = Vec::new();
    let mut c = Component::default();
    let mut cx = Cx { outer: &[], resources: &mut resources };
    body(bytes, 8, &mut c, &mut cx)?;
    c.resources = resources;
    Ok(c)
}

fn body(bytes: &[u8], start: usize, c: &mut Component, cx: &mut Cx<'_>) -> WResult<()> {
    let mut r = Reader::new(bytes);
    r.p = start;
    while !r.eof() {
        let at = r.p;
        let id = r.byte("a section header")?;
        let len = r.u32("a section length")? as usize;
        let body_at = r.p;
        let sec = r.bytes(len, "a section body")?;
        let mut s = Reader::new(sec);
        let rebase = |e: Refusal| Refusal { offset: e.offset + body_at, what: e.what };
        match id {
            0 => {}
            1 => {
                let m = parse::parse(sec).map_err(rebase)?;
                c.modules.push(m);
                s.p = sec.len();
            }
            2 => core_instances(&mut s, c, body_at).map_err(rebase)?,
            3 => return Err(Refusal::at(at, "a core type declared in a component, which nothing this reader links needs")),
            4 => {
                let magic = s.bytes(8, "a nested component's header")?;
                if &magic[0..4] != b"\0asm" || magic[6] != 1 {
                    return Err(Refusal::at(body_at, "a nested component whose header is not a component's"));
                }
                let mut nested = Component::default();
                let mut outer: Vec<Vec<CDef>> = cx.outer.to_vec();
                outer.push(c.types.clone());
                let mut inner = Cx { outer: &outer, resources: cx.resources };
                body(sec, 8, &mut nested, &mut inner).map_err(rebase)?;
                c.components.push(nested);
                s.p = sec.len();
            }
            5 => instances(&mut s, c, body_at).map_err(rebase)?,
            6 => aliases(&mut s, c, cx, body_at).map_err(rebase)?,
            7 => {
                let n = s.u32("the type count").map_err(rebase)?;
                for _ in 0..n {
                    let mut scope = Scope { outer: cx.outer, local: &c.types, resources: cx.resources };
                    let d = deftype(&mut s, &mut scope).map_err(rebase)?;
                    c.types.push(d);
                }
            }
            8 => canons(&mut s, c, cx, body_at).map_err(rebase)?,
            9 => return Err(Refusal::at(at, "a component start function, which this reader does not run")),
            10 => imports(&mut s, c, cx).map_err(rebase)?,
            11 => exports(&mut s, c).map_err(rebase)?,
            12 => return Err(Refusal::at(at, "a component value definition, which this reader does not read")),
            other => return Err(Refusal::at(at, format!("a component section this reader does not know: id {other}"))),
        }
        if id != 0 && id != 4 && !s.eof() {
            return Err(Refusal::at(body_at + s.p, format!("{} unread bytes at the end of component section {id}", sec.len() - s.p)));
        }
    }
    Ok(())
}

/// A name as an import or an export writes it: a length-prefixed string
/// under one of three tags, the third carrying attributes nothing here
/// reads.
fn extern_name(r: &mut Reader<'_>) -> WResult<String> {
    let at = r.p;
    let tag = r.byte("a name's tag")?;
    let name = r.name("an import or export name")?;
    match tag {
        0x00 | 0x01 => {}
        0x02 => {
            let n = r.u32("an attribute count")?;
            for _ in 0..n {
                let k = r.byte("an attribute")?;
                match k {
                    0x00 | 0x01 => {
                        r.name("an attribute's text")?;
                    }
                    0x02 => {
                        extern_name(r)?;
                    }
                    other => return Err(Refusal::at(at, format!("a name attribute this reader does not know: 0x{other:02x}"))),
                }
            }
        }
        other => return Err(Refusal::at(at, format!("a name tag this reader does not know: 0x{other:02x}"))),
    }
    Ok(name)
}

fn core_sort(r: &mut Reader<'_>) -> WResult<CoreSort> {
    let at = r.p;
    match r.byte("a core sort")? {
        0x00 => Ok(CoreSort::Func),
        0x01 => Ok(CoreSort::Table),
        0x02 => Ok(CoreSort::Memory),
        0x03 => Ok(CoreSort::Global),
        0x04 => Err(Refusal::at(at, "a core tag named at the component level")),
        0x10 => Err(Refusal::at(at, "a core type named at the component level")),
        0x11 => Err(Refusal::at(at, "a core module named as an instance's export")),
        0x12 => Err(Refusal::at(at, "a core instance named as an instance's export")),
        other => Err(Refusal::at(at, format!("a core sort this reader does not know: 0x{other:02x}"))),
    }
}

/// A component sort, or `None` where the byte says `core` and the core sort
/// follows.
fn sort(r: &mut Reader<'_>) -> WResult<Result<Sort, CoreSort>> {
    let at = r.p;
    match r.byte("a sort")? {
        0x00 => Ok(Err(core_sort(r)?)),
        0x01 => Ok(Ok(Sort::Func)),
        0x02 => Err(Refusal::at(at, "a component value, which this reader does not read")),
        0x03 => Ok(Ok(Sort::Type)),
        0x04 => Err(Refusal::at(at, "a component named as a value, which this reader does not link")),
        0x05 => Ok(Ok(Sort::Instance)),
        other => Err(Refusal::at(at, format!("a sort this reader does not know: 0x{other:02x}"))),
    }
}

fn core_instances(r: &mut Reader<'_>, c: &mut Component, base: usize) -> WResult<()> {
    let n = r.u32("the core instance count")?;
    for _ in 0..n {
        let at = r.p + base;
        let tag = r.byte("a core instance")?;
        match tag {
            0x00 => {
                let module = r.u32("a module index")?;
                let na = r.u32("an argument count")?;
                let mut args = Vec::with_capacity(na as usize);
                for _ in 0..na {
                    let name = r.name("an argument name")?;
                    let k = r.byte("an argument sort")?;
                    if k != 0x12 {
                        return Err(Refusal::at(at, format!("a core instantiation argument that is not an instance: sort 0x{k:02x}")));
                    }
                    args.push((name, r.u32("an instance index")?));
                }
                c.core_instances.push(CoreInst::Instantiate { module, args, offset: at });
            }
            0x01 => {
                let ne = r.u32("an export count")?;
                let mut exports = Vec::with_capacity(ne as usize);
                for _ in 0..ne {
                    let name = r.name("an export name")?;
                    let s = core_sort(r)?;
                    exports.push((name, s, r.u32("an export index")?));
                }
                c.core_instances.push(CoreInst::Exports(exports));
            }
            other => return Err(Refusal::at(at, format!("a core instance form this reader does not know: 0x{other:02x}"))),
        }
    }
    Ok(())
}

fn instances(r: &mut Reader<'_>, c: &mut Component, base: usize) -> WResult<()> {
    let n = r.u32("the instance count")?;
    for _ in 0..n {
        let at = r.p + base;
        let tag = r.byte("an instance")?;
        match tag {
            0x00 => {
                let component = r.u32("a component index")?;
                let na = r.u32("an argument count")?;
                let mut args = Vec::with_capacity(na as usize);
                for _ in 0..na {
                    let name = r.name("an argument name")?;
                    let s = match sort(r)? {
                        Ok(s) => s,
                        Err(_) => return Err(Refusal::at(at, "a core definition handed to a nested component")),
                    };
                    args.push((name, s, r.u32("an argument index")?));
                }
                c.instances.push(CInst::Nested { component, args, offset: at });
            }
            0x01 => {
                let ne = r.u32("an export count")?;
                let mut exports = Vec::with_capacity(ne as usize);
                for _ in 0..ne {
                    let name = extern_name(r)?;
                    let s = match sort(r)? {
                        Ok(s) => s,
                        Err(_) => return Err(Refusal::at(at, "a core definition exported from an instance")),
                    };
                    exports.push((name, s, r.u32("an export index")?));
                }
                c.instances.push(CInst::Exports(exports));
            }
            other => return Err(Refusal::at(at, format!("an instance form this reader does not know: 0x{other:02x}"))),
        }
    }
    Ok(())
}

fn aliases(r: &mut Reader<'_>, c: &mut Component, cx: &mut Cx<'_>, base: usize) -> WResult<()> {
    let n = r.u32("the alias count")?;
    for _ in 0..n {
        let at = r.p + base;
        let s = sort(r)?;
        let kind = r.byte("an alias kind")?;
        match (kind, s) {
            (0x00, Ok(sort)) => {
                let inst = r.u32("an instance index")?;
                let name = r.name("an export name")?;
                let def = instance_export(c, inst, &name, sort, at)?;
                match def {
                    Def::Func(f) => c.funcs.push(f),
                    Def::Type(d) => c.types.push(d),
                    Def::Instance(i) => c.instances.push(i),
                }
            }
            (0x01, Err(cs)) => {
                let inst = r.u32("a core instance index")?;
                let name = r.name("an export name")?;
                let a = CoreAlias { inst, name, offset: at };
                match cs {
                    CoreSort::Func => c.core_funcs.push(CoreFn::Export { inst: a.inst, name: a.name, offset: at }),
                    CoreSort::Table => c.core_tables.push(a),
                    CoreSort::Memory => c.core_memories.push(a),
                    CoreSort::Global => c.core_globals.push(a),
                }
            }
            (0x02, Ok(Sort::Type)) => {
                let ct = r.u32("an outer count")?;
                let idx = r.u32("a type index")?;
                let scope = Scope { outer: cx.outer, local: &c.types, resources: cx.resources };
                let d = scope.outer_type(ct, idx, at)?;
                c.types.push(d);
            }
            (0x02, _) => return Err(Refusal::at(at, "an outer alias of something other than a type")),
            (0x00, Err(_)) => return Err(Refusal::at(at, "an export alias naming a core sort")),
            (0x01, Ok(_)) => return Err(Refusal::at(at, "a core export alias naming a component sort")),
            (other, _) => return Err(Refusal::at(at, format!("an alias kind this reader does not know: 0x{other:02x}"))),
        }
    }
    Ok(())
}

enum Def {
    Func(CFunc),
    Type(CDef),
    Instance(CInst),
}

/// What an instance exports under a name, in the sort asked for.
fn instance_export(c: &Component, inst: u32, name: &str, sort: Sort, at: usize) -> WResult<Def> {
    let Some(i) = c.instances.get(inst as usize) else {
        return Err(Refusal::at(at, format!("an alias naming instance {inst}, which this component does not have")));
    };
    match i {
        CInst::Import { name: iface, ty } => {
            let Some((_, e)) = ty.exports.iter().find(|(n, _)| n == name) else {
                return Err(Refusal::at(at, format!("`{iface}` exports no `{name}`")));
            };
            match (sort, e) {
                (Sort::Func, IExport::Func(ft)) => {
                    Ok(Def::Func(CFunc::Host { iface: iface.clone(), name: name.to_string(), ty: ft.clone() }))
                }
                (Sort::Type, IExport::Type(t)) => Ok(Def::Type(CDef::Val(t.clone()))),
                (Sort::Instance, _) => Err(Refusal::at(at, format!("`{iface}.{name}` aliased as an instance"))),
                _ => Err(Refusal::at(at, format!("`{iface}.{name}` aliased as the wrong sort"))),
            }
        }
        CInst::Exports(list) => {
            let Some((_, s, idx)) = list.iter().find(|(n, _, _)| n == name) else {
                return Err(Refusal::at(at, format!("an instance exporting no `{name}`")));
            };
            if *s != sort {
                return Err(Refusal::at(at, format!("`{name}` aliased as the wrong sort")));
            }
            match sort {
                Sort::Func => Ok(Def::Func(c.funcs[*idx as usize].clone())),
                Sort::Type => Ok(Def::Type(c.types[*idx as usize].clone())),
                Sort::Instance => Ok(Def::Instance(c.instances[*idx as usize].clone())),
            }
        }
        CInst::Nested { component, args, offset } => {
            let Some(n) = c.components.get(*component as usize) else {
                return Err(Refusal::at(*offset, "an instantiation of a component this file does not have"));
            };
            let Some((_, s, idx)) = n.exports.iter().find(|(x, _, _)| x == name) else {
                return Err(Refusal::at(at, format!("a nested component exporting no `{name}`")));
            };
            if *s != sort || sort != Sort::Func {
                return Err(Refusal::at(at, format!("`{name}` of a nested component is not a function")));
            }
            // A nested component that only hands back what it was given is
            // what `wasm-component-ld` writes around an export; one with
            // definitions of its own would be a second program to link.
            match n.funcs.get(*idx as usize) {
                Some(CFunc::Param { name: pname, .. }) => {
                    let Some((_, ps, pidx)) = args.iter().find(|(a, _, _)| a == pname) else {
                        return Err(Refusal::at(*offset, format!("a nested component instantiated without its `{pname}`")));
                    };
                    if *ps != Sort::Func {
                        return Err(Refusal::at(*offset, format!("`{pname}` handed to a nested component is not a function")));
                    }
                    Ok(Def::Func(c.funcs[*pidx as usize].clone()))
                }
                _ => Err(Refusal::at(at, format!("`{name}`: a nested component with definitions of its own"))),
            }
        }
    }
}

fn canon_opts(r: &mut Reader<'_>, at: usize) -> WResult<Opts> {
    let n = r.u32("an option count")?;
    let mut o = Opts::default();
    for _ in 0..n {
        match r.byte("a canonical option")? {
            0x00 => {}
            0x01 | 0x02 => return Err(Refusal::at(at, "a string encoding other than UTF-8, which this runtime does not transcode")),
            0x03 => o.memory = Some(r.u32("a memory index")?),
            0x04 => o.realloc = Some(r.u32("a realloc function")?),
            0x05 => o.post_return = Some(r.u32("a post-return function")?),
            0x06 => o.is_async = true,
            0x07 => o.callback = Some(r.u32("a callback function")?),
            other => return Err(Refusal::at(at, format!("a canonical option this reader does not know: 0x{other:02x}"))),
        }
    }
    Ok(o)
}

fn canons(r: &mut Reader<'_>, c: &mut Component, cx: &mut Cx<'_>, base: usize) -> WResult<()> {
    let n = r.u32("the canonical definition count")?;
    for _ in 0..n {
        let at = r.p + base;
        let op = r.byte("a canonical definition")?;
        match op {
            0x00 => {
                if r.byte("a sort")? != 0x00 {
                    return Err(Refusal::at(at, "a lift of something other than a core function"));
                }
                let core = r.u32("a core function index")?;
                let opts = canon_opts(r, at)?;
                let ft = r.u32("a function type")?;
                let Some(CDef::Func(ty)) = c.types.get(ft as usize) else {
                    return Err(Refusal::at(at, format!("a lift naming type {ft}, which is not a function type")));
                };
                c.funcs.push(CFunc::Lift { core, ty: ty.clone(), opts, offset: at });
            }
            0x01 => {
                if r.byte("a sort")? != 0x00 {
                    return Err(Refusal::at(at, "a lower of something other than a function"));
                }
                let func = r.u32("a function index")?;
                let opts = canon_opts(r, at)?;
                c.core_funcs.push(CoreFn::Lower { func, opts, offset: at });
            }
            0x02 => return Err(Refusal::at(at, "`resource.new`: a resource the component defines itself")),
            0x03 => {
                let rt = r.u32("a resource type")?;
                let Some(CDef::Val(CTy::Resource(id))) = c.types.get(rt as usize) else {
                    return Err(Refusal::at(at, format!("`resource.drop` naming type {rt}, which is not a resource")));
                };
                c.core_funcs.push(CoreFn::Drop { resource: *id, offset: at });
            }
            0x04 => return Err(Refusal::at(at, "`resource.rep`: a resource the component defines itself")),
            0x26..=0x2f => {
                return Err(Refusal::at(at, "a `thread.*` built-in: cooperative threads, which no toolchain builds yet"));
            }
            other => {
                let op = builtin(other, r, c, cx, at)?;
                c.core_funcs.push(CoreFn::Builtin { op, offset: at });
            }
        }
    }
    Ok(())
}

/// A stream or future type named by a built-in, which must be one.
fn stream_or_future(r: &mut Reader<'_>, c: &Component, at: usize, what: &str) -> WResult<CTy> {
    let t = r.u32("a type index")?;
    match c.types.get(t as usize) {
        Some(CDef::Val(ty @ CTy::Stream(_))) if what == "stream" => Ok(ty.clone()),
        Some(CDef::Val(ty @ CTy::Future(_))) if what == "future" => Ok(ty.clone()),
        _ => Err(Refusal::at(at, format!("a {what} built-in naming type {t}, which is not a {what} type"))),
    }
}

/// The `async?` marker a cancel or a `subtask.cancel` carries.
fn async_flag(r: &mut Reader<'_>, at: usize) -> WResult<bool> {
    match r.byte("an async marker")? {
        0x00 => Ok(false),
        0x01 => Ok(true),
        other => Err(Refusal::at(at, format!("an async marker with tag 0x{other:02x}"))),
    }
}

/// The `(memory m)` immediate of `waitable-set.wait` and `poll`.
fn memory_immediate(r: &mut Reader<'_>, at: usize) -> WResult<u32> {
    if r.byte("a memory option")? != 0x00 {
        return Err(Refusal::at(at, "a waitable-set built-in with an immediate that is not a memory"));
    }
    r.u32("a memory index")
}

fn builtin(op: u8, r: &mut Reader<'_>, c: &Component, cx: &mut Cx<'_>, at: usize) -> WResult<Builtin> {
    Ok(match op {
        0x24 => Builtin::BackpressureInc,
        0x25 => Builtin::BackpressureDec,
        0x09 => {
            let result = match r.byte("a result list")? {
                0x00 => {
                    let scope = Scope { outer: cx.outer, local: &c.types, resources: cx.resources };
                    Some(valtype(r, &scope)?)
                }
                0x01 => {
                    if r.byte("a result count")? != 0x00 {
                        return Err(Refusal::at(at, "a named result list, which the component model no longer has"));
                    }
                    None
                }
                other => return Err(Refusal::at(at, format!("a result list with tag 0x{other:02x}"))),
            };
            let opts = canon_opts(r, at)?;
            Builtin::TaskReturn { result, opts }
        }
        0x05 => Builtin::TaskCancel,
        0x0a | 0x0b => {
            if r.byte("a context slot type")? != 0x7f {
                return Err(Refusal::at(at, "a context slot that is not an `i32`"));
            }
            let i = r.u32("a context slot")?;
            if i >= 2 {
                return Err(Refusal::at(at, format!("context slot {i}, where a thread has two")));
            }
            if op == 0x0a { Builtin::ContextGet(i) } else { Builtin::ContextSet(i) }
        }
        0x06 => Builtin::SubtaskCancel { is_async: async_flag(r, at)? },
        0x0d => Builtin::SubtaskDrop,
        0x0e => Builtin::StreamNew(stream_or_future(r, c, at, "stream")?),
        0x0f => {
            let ty = stream_or_future(r, c, at, "stream")?;
            Builtin::StreamRead { ty, opts: canon_opts(r, at)? }
        }
        0x10 => {
            let ty = stream_or_future(r, c, at, "stream")?;
            Builtin::StreamWrite { ty, opts: canon_opts(r, at)? }
        }
        0x11 => {
            let ty = stream_or_future(r, c, at, "stream")?;
            Builtin::StreamCancelRead { ty, is_async: async_flag(r, at)? }
        }
        0x12 => {
            let ty = stream_or_future(r, c, at, "stream")?;
            Builtin::StreamCancelWrite { ty, is_async: async_flag(r, at)? }
        }
        0x13 => Builtin::StreamDropReadable(stream_or_future(r, c, at, "stream")?),
        0x14 => Builtin::StreamDropWritable(stream_or_future(r, c, at, "stream")?),
        0x15 => Builtin::FutureNew(stream_or_future(r, c, at, "future")?),
        0x16 => {
            let ty = stream_or_future(r, c, at, "future")?;
            Builtin::FutureRead { ty, opts: canon_opts(r, at)? }
        }
        0x17 => {
            let ty = stream_or_future(r, c, at, "future")?;
            Builtin::FutureWrite { ty, opts: canon_opts(r, at)? }
        }
        0x18 => {
            let ty = stream_or_future(r, c, at, "future")?;
            Builtin::FutureCancelRead { ty, is_async: async_flag(r, at)? }
        }
        0x19 => {
            let ty = stream_or_future(r, c, at, "future")?;
            Builtin::FutureCancelWrite { ty, is_async: async_flag(r, at)? }
        }
        0x1a => Builtin::FutureDropReadable(stream_or_future(r, c, at, "future")?),
        0x1b => Builtin::FutureDropWritable(stream_or_future(r, c, at, "future")?),
        0x1c => Builtin::ErrorContextNew(canon_opts(r, at)?),
        0x1d => Builtin::ErrorContextDebugMessage(canon_opts(r, at)?),
        0x1e => Builtin::ErrorContextDrop,
        0x1f => Builtin::WaitableSetNew,
        0x20 => Builtin::WaitableSetWait { memory: memory_immediate(r, at)? },
        0x21 => Builtin::WaitableSetPoll { memory: memory_immediate(r, at)? },
        0x22 => Builtin::WaitableSetDrop,
        0x23 => Builtin::WaitableJoin,
        0x0c => {
            if r.byte("a yield marker")? != 0x00 {
                return Err(Refusal::at(at, "a `thread.yield` with a cancellable marker, which the format does not have"));
            }
            Builtin::ThreadYield
        }
        other => return Err(Refusal::at(at, format!("a canonical built-in this reader does not know: 0x{other:02x}"))),
    })
}

fn imports(r: &mut Reader<'_>, c: &mut Component, cx: &mut Cx<'_>) -> WResult<()> {
    let n = r.u32("the import count")?;
    for _ in 0..n {
        let at = r.p;
        let name = extern_name(r)?;
        let kind = r.byte("an import's kind")?;
        match kind {
            0x05 => {
                let t = r.u32("an instance type")?;
                let Some(CDef::Instance(ty)) = c.types.get(t as usize) else {
                    return Err(Refusal::at(at, format!("`{name}` imported as an instance of type {t}, which is not an instance type")));
                };
                let ty = ty.clone();
                for (_, e) in &ty.exports {
                    if let IExport::Type(CTy::Resource(id)) = e
                        && let Some(info) = cx.resources.get_mut(*id as usize)
                        && info.iface.is_none()
                    {
                        info.iface = Some(name.clone());
                    }
                }
                c.instances.push(CInst::Import { name, ty });
            }
            0x01 => {
                let t = r.u32("a function type")?;
                let Some(CDef::Func(ty)) = c.types.get(t as usize) else {
                    return Err(Refusal::at(at, format!("`{name}` imported as a function of type {t}, which is not a function type")));
                };
                c.funcs.push(CFunc::Param { name, ty: ty.clone() });
            }
            0x00 => return Err(Refusal::at(at, format!("`{name}`: a core module imported by a component"))),
            0x02 => return Err(Refusal::at(at, format!("`{name}`: a value imported by a component"))),
            // A type imported by name: one equal to a type already in the
            // index space, which is how an exported interface names a
            // resource of an imported one, or a fresh resource nothing here
            // can supply.
            0x03 => {
                let bound = r.byte("a type bound")?;
                match bound {
                    0x00 => {
                        let idx = r.u32("a type index")?;
                        let Some(t) = c.types.get(idx as usize).cloned() else {
                            return Err(Refusal::at(at, format!("`{name}` imported as type {idx}, which this component does not have")));
                        };
                        c.types.push(t);
                    }
                    0x01 => {
                        let id = cx.resources.len() as u32;
                        cx.resources.push(ResourceInfo { name: name.clone(), iface: None });
                        c.types.push(CDef::Val(CTy::Resource(id)));
                    }
                    other => return Err(Refusal::at(at, format!("a type bound this reader does not know: 0x{other:02x}"))),
                }
            }
            0x04 => return Err(Refusal::at(at, format!("`{name}`: a component imported by a component"))),
            other => return Err(Refusal::at(at, format!("an import kind this reader does not know: 0x{other:02x}"))),
        }
    }
    Ok(())
}

fn exports(r: &mut Reader<'_>, c: &mut Component) -> WResult<()> {
    let n = r.u32("the export count")?;
    for _ in 0..n {
        let at = r.p;
        let name = extern_name(r)?;
        let s = match sort(r)? {
            Ok(s) => s,
            Err(_) => return Err(Refusal::at(at, format!("`{name}`: a core definition exported by a component"))),
        };
        let idx = r.u32("an export index")?;
        if r.byte("an export's declared type")? == 0x01 {
            // The externtype is a supertype the exporter chose to declare; the
            // definition's own is what this reader links against.
            let kind = r.byte("an extern type")?;
            match kind {
                0x00 => {
                    r.byte("a core type sort")?;
                    r.u32("a core type index")?;
                }
                0x03 => {
                    if r.byte("a type bound")? == 0x00 {
                        r.u32("a type index")?;
                    }
                }
                _ => {
                    r.u32("a type index")?;
                }
            }
        }
        // An export is also a new index in its sort's space, aliasing what
        // it exported.
        match s {
            Sort::Func => {
                let f = c.funcs.get(idx as usize).cloned().ok_or_else(|| Refusal::at(at, format!("`{name}` exporting function {idx}, which this component does not have")))?;
                c.funcs.push(f);
            }
            Sort::Type => {
                let t = c.types.get(idx as usize).cloned().ok_or_else(|| Refusal::at(at, format!("`{name}` exporting type {idx}, which this component does not have")))?;
                c.types.push(t);
            }
            Sort::Instance => {
                let i = c.instances.get(idx as usize).cloned().ok_or_else(|| Refusal::at(at, format!("`{name}` exporting instance {idx}, which this component does not have")))?;
                c.instances.push(i);
            }
        }
        c.exports.push((name, s, idx));
    }
    Ok(())
}

// ------------------------------------------------------------------ types

/// The type index spaces a type may refer to while it is being read: the
/// scope it is in, and every enclosing one for an outer alias.
struct Scope<'a> {
    outer: Outer<'a>,
    local: &'a [CDef],
    resources: &'a mut Vec<ResourceInfo>,
}

impl Scope<'_> {
    fn val(&self, idx: u32, at: usize) -> WResult<CTy> {
        match self.local.get(idx as usize) {
            Some(CDef::Val(t)) => Ok(t.clone()),
            Some(_) => Err(Refusal::at(at, format!("type {idx} used as a value type, which it is not"))),
            None => Err(Refusal::at(at, format!("type {idx}, which this scope does not have"))),
        }
    }

    fn outer_type(&self, ct: u32, idx: u32, at: usize) -> WResult<CDef> {
        let space: &[CDef] = if ct == 0 {
            self.local
        } else {
            let depth = self.outer.len();
            let Some(k) = depth.checked_sub(ct as usize) else {
                return Err(Refusal::at(at, format!("an outer alias reaching {ct} scopes out of {depth}")));
            };
            &self.outer[k]
        };
        space.get(idx as usize).cloned().ok_or_else(|| Refusal::at(at, format!("an outer alias of type {idx}, which that scope does not have")))
    }
}

/// A value type reference: a primitive by its opcode, or an index.
fn valtype(r: &mut Reader<'_>, s: &Scope<'_>) -> WResult<CTy> {
    let at = r.p;
    match r.peek() {
        Some(b) if (0x40..=0x7f).contains(&b) => {
            r.byte("a value type")?;
            prim(b, at)
        }
        _ => {
            let idx = r.u32("a type index")?;
            s.val(idx, at)
        }
    }
}

fn prim(b: u8, at: usize) -> WResult<CTy> {
    Ok(match b {
        0x7f => CTy::Bool,
        0x7e => CTy::S8,
        0x7d => CTy::U8,
        0x7c => CTy::S16,
        0x7b => CTy::U16,
        0x7a => CTy::S32,
        0x79 => CTy::U32,
        0x78 => CTy::S64,
        0x77 => CTy::U64,
        0x76 => CTy::F32,
        0x75 => CTy::F64,
        0x74 => CTy::Char,
        0x73 => CTy::String,
        0x64 => CTy::ErrorContext,
        other => return Err(Refusal::at(at, format!("a value type this reader does not know: 0x{other:02x}"))),
    })
}

fn maybe_valtype(r: &mut Reader<'_>, s: &Scope<'_>) -> WResult<Option<CTy>> {
    let at = r.p;
    match r.byte("an optional type")? {
        0x00 => Ok(None),
        0x01 => Ok(Some(valtype(r, s)?)),
        other => Err(Refusal::at(at, format!("an optional type with tag 0x{other:02x}"))),
    }
}

fn functype(r: &mut Reader<'_>, s: &Scope<'_>) -> WResult<CFuncTy> {
    let np = r.u32("a parameter count")?;
    let mut params = Vec::with_capacity(np as usize);
    for _ in 0..np {
        r.name("a parameter label")?;
        params.push(valtype(r, s)?);
    }
    let at = r.p;
    let result = match r.byte("a result list")? {
        0x00 => Some(valtype(r, s)?),
        0x01 => {
            if r.byte("a result count")? != 0x00 {
                return Err(Refusal::at(at, "a named result list, which the component model no longer has"));
            }
            None
        }
        other => return Err(Refusal::at(at, format!("a result list with tag 0x{other:02x}"))),
    };
    Ok(CFuncTy { params, result, is_async: false })
}

fn deftype(r: &mut Reader<'_>, s: &mut Scope<'_>) -> WResult<CDef> {
    let at = r.p;
    let b = r.byte("a type definition")?;
    Ok(match b {
        0x40 => CDef::Func(functype(r, s)?),
        0x43 => CDef::Func(CFuncTy { is_async: true, ..functype(r, s)? }),
        0x41 => return Err(Refusal::at(at, "a component type, which nothing this reader links declares")),
        0x42 => CDef::Instance(instancetype(r, s)?),
        0x3f => return Err(Refusal::at(at, "a resource the component defines itself, which this reader does not build")),
        other => CDef::Val(defvaltype(other, r, s, at)?),
    })
}

fn defvaltype(b: u8, r: &mut Reader<'_>, s: &Scope<'_>, at: usize) -> WResult<CTy> {
    Ok(match b {
        0x72 => {
            let n = r.u32("a field count")?;
            let mut fields = Vec::with_capacity(n as usize);
            for _ in 0..n {
                r.name("a field label")?;
                fields.push(valtype(r, s)?);
            }
            CTy::Record(fields)
        }
        0x71 => {
            let n = r.u32("a case count")?;
            let mut cases = Vec::with_capacity(n as usize);
            for _ in 0..n {
                r.name("a case label")?;
                let t = maybe_valtype(r, s)?;
                if r.byte("a case's refines")? != 0x00 {
                    return Err(Refusal::at(at, "a variant case with a `refines` clause"));
                }
                cases.push(t);
            }
            CTy::Variant(cases)
        }
        0x70 => CTy::List(Box::new(valtype(r, s)?)),
        0x67 => {
            let t = valtype(r, s)?;
            CTy::FixedList(Box::new(t), r.u32("a list length")?)
        }
        0x6f => {
            let n = r.u32("a tuple length")?;
            let mut ts = Vec::with_capacity(n as usize);
            for _ in 0..n {
                ts.push(valtype(r, s)?);
            }
            CTy::Tuple(ts)
        }
        0x6e => {
            let n = r.u32("a flag count")?;
            for _ in 0..n {
                r.name("a flag label")?;
            }
            CTy::Flags(n)
        }
        0x6d => {
            let n = r.u32("an enum count")?;
            for _ in 0..n {
                r.name("an enum label")?;
            }
            CTy::Enum(n)
        }
        0x6b => CTy::Option(Box::new(valtype(r, s)?)),
        0x6a => {
            let ok = maybe_valtype(r, s)?;
            let err = maybe_valtype(r, s)?;
            CTy::Result(ok.map(Box::new), err.map(Box::new))
        }
        0x69 => CTy::Own(resource_of(r, s, at)?),
        0x68 => CTy::Borrow(resource_of(r, s, at)?),
        0x66 => CTy::Stream(maybe_valtype(r, s)?.map(Box::new)),
        0x65 => CTy::Future(maybe_valtype(r, s)?.map(Box::new)),
        0x63 => return Err(Refusal::at(at, "a `map` type, which this reader does not read")),
        other => prim(other, at)?,
    })
}

fn resource_of(r: &mut Reader<'_>, s: &Scope<'_>, at: usize) -> WResult<u32> {
    let idx = r.u32("a resource type index")?;
    match s.val(idx, at)? {
        CTy::Resource(id) => Ok(id),
        _ => Err(Refusal::at(at, format!("a handle to type {idx}, which is not a resource"))),
    }
}

fn instancetype(r: &mut Reader<'_>, s: &mut Scope<'_>) -> WResult<IType> {
    let n = r.u32("a declaration count")?;
    let mut local: Vec<CDef> = Vec::new();
    let mut exports = Vec::new();
    // The instance type's own type space starts empty; the component's is
    // one scope out.
    let mut outer: Vec<Vec<CDef>> = s.outer.to_vec();
    outer.push(s.local.to_vec());
    for _ in 0..n {
        let at = r.p;
        let d = r.byte("an instance declaration")?;
        match d {
            0x00 => return Err(Refusal::at(at, "a core type declared inside an instance type")),
            0x01 => {
                let mut inner = Scope { outer: &outer, local: &local, resources: s.resources };
                let t = deftype(r, &mut inner)?;
                local.push(t);
            }
            0x02 => {
                let so = sort(r)?;
                let kind = r.byte("an alias kind")?;
                if kind != 0x02 || so != Ok(Sort::Type) {
                    return Err(Refusal::at(at, "an alias inside an instance type that is not an outer type alias"));
                }
                let ct = r.u32("an outer count")?;
                let idx = r.u32("a type index")?;
                let inner = Scope { outer: &outer, local: &local, resources: s.resources };
                let t = inner.outer_type(ct, idx, at)?;
                local.push(t);
            }
            0x04 => {
                let name = extern_name(r)?;
                let kind = r.byte("an export's kind")?;
                match kind {
                    0x01 => {
                        let t = r.u32("a function type")?;
                        let Some(CDef::Func(ft)) = local.get(t as usize) else {
                            return Err(Refusal::at(at, format!("`{name}` exported with type {t}, which is not a function type")));
                        };
                        exports.push((name, IExport::Func(ft.clone())));
                    }
                    0x03 => {
                        let bound = r.byte("a type bound")?;
                        let t = match bound {
                            0x00 => {
                                let idx = r.u32("a type index")?;
                                match local.get(idx as usize) {
                                    Some(CDef::Val(t)) => t.clone(),
                                    _ => return Err(Refusal::at(at, format!("`{name}` exported as type {idx}, which is not a value type"))),
                                }
                            }
                            0x01 => {
                                let id = s.resources.len() as u32;
                                s.resources.push(ResourceInfo { name: name.clone(), iface: None });
                                CTy::Resource(id)
                            }
                            other => return Err(Refusal::at(at, format!("a type bound this reader does not know: 0x{other:02x}"))),
                        };
                        local.push(CDef::Val(t.clone()));
                        exports.push((name, IExport::Type(t)));
                    }
                    0x05 => return Err(Refusal::at(at, format!("`{name}`: an instance exported by an instance type"))),
                    0x00 => return Err(Refusal::at(at, format!("`{name}`: a core module exported by an instance type"))),
                    other => return Err(Refusal::at(at, format!("an export kind this reader does not know: 0x{other:02x}"))),
                }
            }
            other => return Err(Refusal::at(at, format!("an instance declaration this reader does not know: 0x{other:02x}"))),
        }
    }
    Ok(IType { exports })
}

// ------------------------------------------------------------ flattening

const MAX_FLAT_PARAMS: usize = 16;
const MAX_FLAT_RESULTS: usize = 1;

/// The core value types a component value is passed as.
pub fn flatten_type(t: &CTy, out: &mut Vec<ValTy>) {
    match t {
        CTy::Bool | CTy::S8 | CTy::U8 | CTy::S16 | CTy::U16 | CTy::S32 | CTy::U32 | CTy::Char => out.push(ValTy::I32),
        CTy::S64 | CTy::U64 => out.push(ValTy::I64),
        CTy::F32 => out.push(ValTy::F32),
        CTy::F64 => out.push(ValTy::F64),
        CTy::String | CTy::List(_) => {
            out.push(ValTy::I32);
            out.push(ValTy::I32);
        }
        CTy::FixedList(t, n) => {
            for _ in 0..*n {
                flatten_type(t, out);
            }
        }
        CTy::Record(fs) | CTy::Tuple(fs) => {
            for f in fs {
                flatten_type(f, out);
            }
        }
        CTy::Variant(cases) => flatten_variant(cases.iter().map(|c| c.as_ref()), out),
        CTy::Option(t) => flatten_variant([None, Some(&**t)].into_iter(), out),
        CTy::Result(ok, err) => flatten_variant([ok.as_deref(), err.as_deref()].into_iter(), out),
        CTy::Flags(_) | CTy::Enum(_) | CTy::Own(_) | CTy::Borrow(_) | CTy::Resource(_) => out.push(ValTy::I32),
        CTy::Stream(_) | CTy::Future(_) | CTy::ErrorContext => out.push(ValTy::I32),
    }
}

/// The alignment of a value in memory, in bytes, with pointers four wide.
pub fn alignment(t: &CTy) -> u32 {
    match t {
        CTy::Bool | CTy::S8 | CTy::U8 => 1,
        CTy::S16 | CTy::U16 => 2,
        CTy::S32 | CTy::U32 | CTy::F32 | CTy::Char | CTy::String | CTy::List(_) | CTy::ErrorContext => 4,
        CTy::S64 | CTy::U64 | CTy::F64 => 8,
        CTy::FixedList(t, _) => alignment(t),
        CTy::Record(fs) | CTy::Tuple(fs) => fs.iter().map(alignment).max().unwrap_or(1),
        CTy::Variant(cases) => variant_alignment(cases.iter().map(|c| c.as_ref())),
        CTy::Option(t) => variant_alignment([None, Some(&**t)].into_iter()),
        CTy::Result(ok, err) => variant_alignment([ok.as_deref(), err.as_deref()].into_iter()),
        CTy::Flags(n) => flags_size(*n),
        CTy::Enum(n) => discriminant_size(*n),
        CTy::Own(_) | CTy::Borrow(_) | CTy::Resource(_) | CTy::Stream(_) | CTy::Future(_) => 4,
    }
}

/// The bytes a value takes as a list's element.
pub fn elem_size(t: &CTy) -> u32 {
    match t {
        CTy::Bool | CTy::S8 | CTy::U8 => 1,
        CTy::S16 | CTy::U16 => 2,
        CTy::S32 | CTy::U32 | CTy::F32 | CTy::Char | CTy::ErrorContext => 4,
        CTy::S64 | CTy::U64 | CTy::F64 => 8,
        CTy::String | CTy::List(_) => 8,
        CTy::FixedList(t, n) => n * elem_size(t),
        CTy::Record(fs) | CTy::Tuple(fs) => {
            let mut s = 0;
            for f in fs {
                s = align_to(s, alignment(f)) + elem_size(f);
            }
            align_to(s, alignment(t))
        }
        CTy::Variant(cases) => variant_size(cases.iter().map(|c| c.as_ref())),
        CTy::Option(t) => variant_size([None, Some(&**t)].into_iter()),
        CTy::Result(ok, err) => variant_size([ok.as_deref(), err.as_deref()].into_iter()),
        CTy::Flags(n) => flags_size(*n),
        CTy::Enum(n) => discriminant_size(*n),
        CTy::Own(_) | CTy::Borrow(_) | CTy::Resource(_) | CTy::Stream(_) | CTy::Future(_) => 4,
    }
}

fn align_to(p: u32, a: u32) -> u32 {
    p.div_ceil(a) * a
}

/// The smallest integer that numbers `n` cases.
fn discriminant_size(n: u32) -> u32 {
    if n <= 0x100 {
        1
    } else if n <= 0x10000 {
        2
    } else {
        4
    }
}

fn flags_size(n: u32) -> u32 {
    if n <= 8 {
        1
    } else if n <= 16 {
        2
    } else {
        4
    }
}

fn variant_alignment<'a>(cases: impl Iterator<Item = Option<&'a CTy>>) -> u32 {
    let cases: Vec<Option<&CTy>> = cases.collect();
    let payload = cases.iter().flatten().map(|t| alignment(t)).max().unwrap_or(1);
    discriminant_size(cases.len() as u32).max(payload)
}

fn variant_size<'a>(cases: impl Iterator<Item = Option<&'a CTy>>) -> u32 {
    let cases: Vec<Option<&CTy>> = cases.collect();
    let payload_align = cases.iter().flatten().map(|t| alignment(t)).max().unwrap_or(1);
    let payload = cases.iter().flatten().map(|t| elem_size(t)).max().unwrap_or(0);
    let s = align_to(discriminant_size(cases.len() as u32), payload_align) + payload;
    align_to(s, discriminant_size(cases.len() as u32).max(payload_align))
}

/// Whether a stream or future of `t` can be copied between two guest
/// buffers by bytes alone, which the specification allows only for the
/// number types and the empty type.
pub fn is_number_or_empty(t: Option<&CTy>) -> bool {
    matches!(
        t,
        None | Some(CTy::S8 | CTy::U8 | CTy::S16 | CTy::U16 | CTy::S32 | CTy::U32 | CTy::S64 | CTy::U64 | CTy::F32 | CTy::F64)
    )
}

/// A variant is its discriminant and then the join of every case's
/// flattening, position by position, so one static signature carries
/// whichever case is live.
fn flatten_variant<'a>(cases: impl Iterator<Item = Option<&'a CTy>>, out: &mut Vec<ValTy>) {
    let mut flat: Vec<ValTy> = Vec::new();
    for c in cases {
        let Some(t) = c else { continue };
        let mut one = Vec::new();
        flatten_type(t, &mut one);
        for (i, ft) in one.into_iter().enumerate() {
            if i < flat.len() {
                flat[i] = join(flat[i], ft);
            } else {
                flat.push(ft);
            }
        }
    }
    out.push(ValTy::I32);
    out.extend(flat);
}

fn join(a: ValTy, b: ValTy) -> ValTy {
    if a == b {
        return a;
    }
    if matches!((a, b), (ValTy::I32, ValTy::F32) | (ValTy::F32, ValTy::I32)) {
        return ValTy::I32;
    }
    ValTy::I64
}

/// The core signature of a component function as a lowered import calls
/// it: the parameters spilled to memory past sixteen, and a result past one
/// value handed back through a pointer the caller passes last.
pub fn flatten_lower(ft: &CFuncTy) -> FuncTy {
    let mut params = Vec::new();
    for p in &ft.params {
        flatten_type(p, &mut params);
    }
    let mut results = Vec::new();
    if let Some(r) = &ft.result {
        flatten_type(r, &mut results);
    }
    if params.len() > MAX_FLAT_PARAMS {
        params = vec![ValTy::I32];
    }
    if results.len() > MAX_FLAT_RESULTS {
        params.push(ValTy::I32);
        results = Vec::new();
    }
    FuncTy { params, results }
}

const MAX_FLAT_ASYNC_PARAMS: usize = 4;

/// The core signature of a lower under the `async` option: at most four
/// flat parameters before they spill to memory, a pointer for the results
/// where there are any, and the packed subtask status as the one result.
pub fn flatten_lower_async(ft: &CFuncTy) -> FuncTy {
    let mut params = Vec::new();
    for p in &ft.params {
        flatten_type(p, &mut params);
    }
    if params.len() > MAX_FLAT_ASYNC_PARAMS {
        params = vec![ValTy::I32];
    }
    if ft.result.is_some() {
        params.push(ValTy::I32);
    }
    FuncTy { params, results: vec![ValTy::I32] }
}

/// The core signature of a lift under the `async` option: the parameters as
/// a synchronous lift takes them, and either nothing, for a stackful lift
/// that answers through `task.return`, or the packed callback code.
pub fn flatten_lift_async(ft: &CFuncTy, callback: bool) -> FuncTy {
    let mut params = Vec::new();
    for p in &ft.params {
        flatten_type(p, &mut params);
    }
    if params.len() > MAX_FLAT_PARAMS {
        params = vec![ValTy::I32];
    }
    FuncTy { params, results: if callback { vec![ValTy::I32] } else { Vec::new() } }
}

/// The same for a lifted export, where a wide result is answered as a
/// pointer rather than taken as one.
pub fn flatten_lift(ft: &CFuncTy) -> FuncTy {
    let mut params = Vec::new();
    for p in &ft.params {
        flatten_type(p, &mut params);
    }
    let mut results = Vec::new();
    if let Some(r) = &ft.result {
        flatten_type(r, &mut results);
    }
    if params.len() > MAX_FLAT_PARAMS {
        params = vec![ValTy::I32];
    }
    if results.len() > MAX_FLAT_RESULTS {
        results = vec![ValTy::I32];
    }
    FuncTy { params, results }
}

// ----------------------------------------------------------------- linking

/// A core instance of the component, with every import bound: what the
/// loader turns into an `Instance` and the emitter compiles.
pub struct LinkedInstance {
    pub module: Module,
    pub binds: Vec<Bind>,
    pub elems_from: Vec<ForeignElem>,
    pub lowers: Vec<Lowering>,
    pub entry: Option<Entry>,
    pub hidden: bool,
}

/// What `link` answers: the instances in instantiation order, and which of
/// them the program's `import` sees.
pub struct Linked {
    pub instances: Vec<LinkedInstance>,
    pub primary: usize,
}

/// The whole of the interface name a `wasi:*` import carries, split.
fn iface_parts(name: &str) -> Option<(&str, &str)> {
    let (rest, version) = name.split_once('@')?;
    let short = rest.strip_prefix("wasi:")?;
    Some((short, version))
}

/// Which version of WASI an interface name belongs to, and the name
/// without its package and version.
fn wasi_abi(iface: &str, at: usize) -> WResult<(super::host::Abi, &str)> {
    let Some((short, version)) = iface_parts(iface) else {
        return Err(Refusal::at(at, format!("`{iface}`: an import that is not a `wasi:*` interface")));
    };
    if version.starts_with("0.2.") {
        Ok((super::host::Abi::P2, short))
    } else if version.starts_with("0.3.") {
        Ok((super::host::Abi::P3, short))
    } else {
        Err(Refusal::at(at, format!("`{iface}`: WASI {version}, where this runtime hosts 0.2 and 0.3")))
    }
}

/// Whether a value of this type carries pointers into the memory it was
/// written in, which is what stops a stream of it being copied between two
/// instances by bytes alone.
fn has_pointers(t: &CTy) -> bool {
    match t {
        CTy::String | CTy::List(_) => true,
        CTy::FixedList(t, _) | CTy::Option(t) => has_pointers(t),
        CTy::Record(fs) | CTy::Tuple(fs) => fs.iter().any(has_pointers),
        CTy::Variant(cases) => cases.iter().flatten().any(has_pointers),
        CTy::Result(ok, err) => ok.as_deref().is_some_and(has_pointers) || err.as_deref().is_some_and(has_pointers),
        _ => false,
    }
}

/// A stream's or future's element as the runtime is told it: its size in
/// bytes, and its alignment with two bits beside it, one for a number or
/// the empty type and one for a type holding pointers.
fn elem_desc(t: Option<&CTy>) -> (i32, i32) {
    let Some(t) = t else { return (0, 1 | 0x100) };
    let mut kind = alignment(t) as i32;
    if is_number_or_empty(Some(t)) {
        kind |= 0x100;
    }
    if has_pointers(t) {
        kind |= 0x200;
    }
    (elem_size(t) as i32, kind)
}

struct Linker<'a> {
    c: &'a Component,
    base: u32,
    /// The instance each `core_instances` index became, or `None` for an
    /// inline export bag.
    inst_of: Vec<Option<usize>>,
    out: Vec<LinkedInstance>,
    lowers: Vec<Lowering>,
    /// One thunk per distinct `core_funcs` index that is a lowering, so a
    /// lowering named twice is one function.
    thunk_of: Vec<Option<usize>>,
}

impl Linker<'_> {
    fn id(&self, inst: usize) -> u32 {
        self.base + inst as u32
    }

    /// The symbol a core function index answers as a callee.
    fn core_func_sym(&mut self, f: u32, at: usize) -> WResult<(String, FuncTy)> {
        let Some(cf) = self.c.core_funcs.get(f as usize).cloned() else {
            return Err(Refusal::at(at, format!("core function {f}, which this component does not have")));
        };
        match cf {
            CoreFn::Export { inst, name, offset } => self.core_export_func(inst, &name, offset),
            CoreFn::Lower { .. } | CoreFn::Drop { .. } | CoreFn::Builtin { .. } => {
                let k = self.thunk(f as usize)?;
                let l = &self.lowers[k];
                Ok((l.sym.clone(), FuncTy { params: l.params.clone(), results: l.results.clone() }))
            }
        }
    }

    /// The core instance a `core_instances` index names, resolved through
    /// an inline export bag.
    fn core_export(&self, inst: u32, name: &str, sort: CoreSort, at: usize) -> WResult<(usize, u32)> {
        let Some(ci) = self.c.core_instances.get(inst as usize) else {
            return Err(Refusal::at(at, format!("core instance {inst}, which this component does not have")));
        };
        match ci {
            CoreInst::Instantiate { .. } => {
                let Some(li) = self.inst_of[inst as usize] else {
                    return Err(Refusal::at(at, "a core instance read before it was instantiated"));
                };
                let m = &self.out[li].module;
                let kind = match sort {
                    CoreSort::Func => ExternKind::Func,
                    CoreSort::Table => ExternKind::Table,
                    CoreSort::Memory => ExternKind::Memory,
                    CoreSort::Global => ExternKind::Global,
                };
                let Some(e) = m.exports.iter().find(|e| e.name == name && e.kind == kind) else {
                    return Err(Refusal::at(at, format!("core instance {inst} exports no `{name}` of that sort")));
                };
                Ok((li, e.index))
            }
            CoreInst::Exports(list) => {
                let Some((_, s, idx)) = list.iter().find(|(n, _, _)| n == name) else {
                    return Err(Refusal::at(at, format!("a core instance exporting no `{name}`")));
                };
                if *s != sort {
                    return Err(Refusal::at(at, format!("`{name}` exported as the wrong core sort")));
                }
                // The bag names an index in the component's own core space,
                // which is an alias of some instance's export or a lowering.
                match sort {
                    CoreSort::Func => Err(Refusal::at(at, format!("`{name}`: a function bag read as an instance"))),
                    CoreSort::Table => self.alias_target(&self.c.core_tables, *idx, sort, at),
                    CoreSort::Memory => self.alias_target(&self.c.core_memories, *idx, sort, at),
                    CoreSort::Global => self.alias_target(&self.c.core_globals, *idx, sort, at),
                }
            }
        }
    }

    fn alias_target(&self, space: &[CoreAlias], idx: u32, sort: CoreSort, at: usize) -> WResult<(usize, u32)> {
        let Some(a) = space.get(idx as usize) else {
            return Err(Refusal::at(at, format!("core index {idx}, which this component does not have")));
        };
        self.core_export(a.inst, &a.name, sort, a.offset)
    }

    /// A function export of a core instance, as a symbol, following an
    /// import of the exporting module through to what it was bound to.
    fn core_export_func(&mut self, inst: u32, name: &str, at: usize) -> WResult<(String, FuncTy)> {
        let Some(ci) = self.c.core_instances.get(inst as usize) else {
            return Err(Refusal::at(at, format!("core instance {inst}, which this component does not have")));
        };
        if let CoreInst::Exports(list) = ci {
            let Some((_, s, idx)) = list.iter().find(|(n, _, _)| n == name) else {
                return Err(Refusal::at(at, format!("a core instance exporting no `{name}`")));
            };
            if *s != CoreSort::Func {
                return Err(Refusal::at(at, format!("`{name}` exported as the wrong core sort")));
            }
            return self.core_func_sym(*idx, at);
        }
        let (li, index) = self.core_export(inst, name, CoreSort::Func, at)?;
        self.func_in(li, index, at)
    }

    /// The symbol and type of function `index` of a linked instance.
    fn func_in(&self, li: usize, index: u32, at: usize) -> WResult<(String, FuncTy)> {
        let inst = &self.out[li];
        let m = &inst.module;
        let ty = m.func_ty(index).cloned().ok_or_else(|| Refusal::at(at, format!("function {index}, which the module does not have")))?;
        if index < m.imported_funcs {
            match &inst.binds[import_position(m, ExternKind::Func, index)] {
                Bind::Func(sym) => Ok((sym.clone(), ty)),
                Bind::Host(h) => Ok((h.symbol.to_string(), ty)),
                _ => Err(Refusal::at(at, "a function import bound to something that is not a function")),
            }
        } else {
            Ok((format!("ts.wasm.{}.f{index}", self.id(li)), ty))
        }
    }

    /// The thunk for a lowered import, made once.
    fn thunk(&mut self, f: usize) -> WResult<usize> {
        if let Some(k) = self.thunk_of[f] {
            return Ok(k);
        }
        let k = self.lowers.len();
        let l = match self.c.core_funcs[f].clone() {
            CoreFn::Lower { func, opts, offset } => self.lowering(func, &opts, offset)?,
            CoreFn::Drop { resource, offset } => self.drop_thunk(resource, offset)?,
            CoreFn::Builtin { op, offset } => self.builtin_thunk(&op, offset)?,
            CoreFn::Export { .. } => unreachable!("only a lowering is made a thunk"),
        };
        self.lowers.push(Lowering { sym: format!("ts.wasm.{}.low{k}", self.base), ..l });
        self.thunk_of[f] = Some(k);
        Ok(k)
    }

    fn lowering(&mut self, func: u32, opts: &Opts, at: usize) -> WResult<Lowering> {
        let Some(cf) = self.c.funcs.get(func as usize) else {
            return Err(Refusal::at(at, format!("a lower of function {func}, which this component does not have")));
        };
        let CFunc::Host { iface, name, ty } = cf else {
            return Err(Refusal::at(at, "a lower of a function that is not a host import"));
        };
        let (abi, short) = wasi_abi(iface, at)?;
        let Some(host) = super::host::find(abi, short, name) else {
            return Err(Refusal::at(at, format!("`{iface}.{name}` is not a call this runtime hosts")));
        };
        let flat = flatten_lower(ty);
        let (want_params, want_results) = host.signature();
        if flat.params != want_params || flat.results != want_results {
            return Err(Refusal::at(at, format!("`{iface}.{name}` is imported with a signature its interface does not give it")));
        }
        let mem = match opts.memory {
            Some(m) => Some(self.memory_sym(m, at)?),
            None => None,
        };
        let realloc = match opts.realloc {
            Some(f) => Some(self.core_func_sym(f, at)?.0),
            None => None,
        };
        if host.realloc && realloc.is_none() {
            return Err(Refusal::at(at, format!("`{iface}.{name}` lowered without a `realloc`, which its result needs")));
        }
        if opts.post_return.is_some() {
            return Err(Refusal::at(at, "a `post-return` on a lowering, which the component model forbids"));
        }
        if opts.callback.is_some() {
            return Err(Refusal::at(at, "a `callback` on a lowering, which only a lift carries"));
        }
        if !opts.is_async {
            let body = if host.status { Thunk::Blocking } else { Thunk::Direct { immediates: Vec::new() } };
            return Ok(Lowering { sym: String::new(), params: flat.params, results: flat.results, helper: host.symbol, mem, realloc, body });
        }
        // The async form: at most four flat parameters before they spill
        // to memory, a pointer for any result, the status as the answer.
        let packed = flatten_lower_async(ty);
        let mut flat_params = Vec::new();
        for p in &ty.params {
            flatten_type(p, &mut flat_params);
        }
        let spilled = if flat_params.len() > MAX_FLAT_ASYNC_PARAMS { Some(ty.params.clone()) } else { None };
        let mut flat_results = Vec::new();
        if let Some(r) = &ty.result {
            flatten_type(r, &mut flat_results);
        }
        if mem.is_none() && (spilled.is_some() || !flat_results.is_empty()) {
            return Err(Refusal::at(at, format!("`{iface}.{name}` lowered `async` with no memory, which its arguments or result need")));
        }
        let helper_retptr = flat_results.len() > MAX_FLAT_RESULTS;
        let store = match (&ty.result, flat_results.len()) {
            (Some(r), 1) if !host.status => Some((flat_results[0], elem_size(r))),
            _ => None,
        };
        let body = Thunk::Async(AsyncThunk { spilled, helper_params: want_params, helper_retptr, status: host.status, store });
        Ok(Lowering { sym: String::new(), params: packed.params, results: packed.results, helper: host.symbol, mem, realloc, body })
    }

    /// One of the async ABI's built-ins as a thunk over its helper: the
    /// element type a stream or future carries goes as two constants, its
    /// size and its kind, and the `async` marker as a third.
    fn builtin_thunk(&mut self, op: &Builtin, at: usize) -> WResult<Lowering> {
        use ValTy::{I32, I64};
        let mem_of = |me: &Self, o: &Opts| -> WResult<Option<String>> {
            match o.memory {
                Some(m) => Ok(Some(me.memory_sym(m, at)?)),
                None => Ok(None),
            }
        };
        let realloc_of = |me: &mut Self, o: &Opts| -> WResult<Option<String>> {
            match o.realloc {
                Some(f) => Ok(Some(me.core_func_sym(f, at)?.0)),
                None => Ok(None),
            }
        };
        let elem = |t: &CTy| -> WResult<Vec<i32>> {
            let inner = match t {
                CTy::Stream(inner) | CTy::Future(inner) => inner.as_deref(),
                _ => return Err(Refusal::at(at, "a stream built-in over a type that is not a stream")),
            };
            let (size, kind) = elem_desc(inner);
            Ok(vec![size, kind])
        };
        let direct = |helper: &'static str, immediates: Vec<i32>, params: Vec<ValTy>, results: Vec<ValTy>, mem: Option<String>, realloc: Option<String>| Lowering {
            sym: String::new(),
            params,
            results,
            helper,
            mem,
            realloc,
            body: Thunk::Direct { immediates },
        };
        Ok(match op {
            Builtin::BackpressureInc => direct("ts_wasi3_backpressure_inc", vec![], vec![], vec![], None, None),
            Builtin::BackpressureDec => direct("ts_wasi3_backpressure_dec", vec![], vec![], vec![], None, None),
            Builtin::TaskCancel => direct("ts_wasi3_task_cancel", vec![], vec![], vec![], None, None),
            Builtin::ThreadYield => direct("ts_wasi3_thread_yield", vec![], vec![], vec![I32], None, None),
            Builtin::ContextGet(i) => direct("ts_wasi3_context_get", vec![*i as i32], vec![], vec![I32], None, None),
            Builtin::ContextSet(i) => direct("ts_wasi3_context_set", vec![*i as i32], vec![I32], vec![], None, None),
            Builtin::SubtaskCancel { is_async } => direct("ts_wasi3_subtask_cancel", vec![i32::from(*is_async)], vec![I32], vec![I32], None, None),
            Builtin::SubtaskDrop => direct("ts_wasi3_subtask_drop", vec![], vec![I32], vec![], None, None),
            Builtin::WaitableSetNew => direct("ts_wasi3_waitable_set_new", vec![], vec![], vec![I32], None, None),
            Builtin::WaitableSetDrop => direct("ts_wasi3_waitable_set_drop", vec![], vec![I32], vec![], None, None),
            Builtin::WaitableJoin => direct("ts_wasi3_waitable_join", vec![], vec![I32, I32], vec![], None, None),
            Builtin::WaitableSetWait { memory } => {
                let mem = Some(self.memory_sym(*memory, at)?);
                direct("ts_wasi3_waitable_set_wait", vec![], vec![I32, I32], vec![I32], mem, None)
            }
            Builtin::WaitableSetPoll { memory } => {
                let mem = Some(self.memory_sym(*memory, at)?);
                direct("ts_wasi3_waitable_set_poll", vec![], vec![I32, I32], vec![I32], mem, None)
            }
            Builtin::StreamNew(t) => direct("ts_wasi3_stream_new", elem(t)?, vec![], vec![I64], None, None),
            Builtin::FutureNew(t) => direct("ts_wasi3_future_new", elem(t)?, vec![], vec![I64], None, None),
            Builtin::StreamRead { ty, opts } | Builtin::StreamWrite { ty, opts } => {
                let helper = if matches!(op, Builtin::StreamRead { .. }) { "ts_wasi3_stream_read" } else { "ts_wasi3_stream_write" };
                let mut imm = elem(ty)?;
                imm.push(i32::from(opts.is_async));
                let mem = mem_of(self, opts)?;
                let realloc = realloc_of(self, opts)?;
                if mem.is_none() && !matches!(ty, CTy::Stream(None)) {
                    return Err(Refusal::at(at, "a stream copy lowered with no memory, which its buffer lives in"));
                }
                direct(helper, imm, vec![I32, I32, I32], vec![I32], mem, realloc)
            }
            Builtin::FutureRead { ty, opts } | Builtin::FutureWrite { ty, opts } => {
                let helper = if matches!(op, Builtin::FutureRead { .. }) { "ts_wasi3_future_read" } else { "ts_wasi3_future_write" };
                let mut imm = elem(ty)?;
                imm.push(i32::from(opts.is_async));
                let mem = mem_of(self, opts)?;
                let realloc = realloc_of(self, opts)?;
                if mem.is_none() && !matches!(ty, CTy::Future(None)) {
                    return Err(Refusal::at(at, "a future copy lowered with no memory, which its buffer lives in"));
                }
                direct(helper, imm, vec![I32, I32], vec![I32], mem, realloc)
            }
            Builtin::StreamCancelRead { is_async, .. } => direct("ts_wasi3_stream_cancel_read", vec![i32::from(*is_async)], vec![I32], vec![I32], None, None),
            Builtin::StreamCancelWrite { is_async, .. } => direct("ts_wasi3_stream_cancel_write", vec![i32::from(*is_async)], vec![I32], vec![I32], None, None),
            Builtin::FutureCancelRead { is_async, .. } => direct("ts_wasi3_future_cancel_read", vec![i32::from(*is_async)], vec![I32], vec![I32], None, None),
            Builtin::FutureCancelWrite { is_async, .. } => direct("ts_wasi3_future_cancel_write", vec![i32::from(*is_async)], vec![I32], vec![I32], None, None),
            Builtin::StreamDropReadable(_) => direct("ts_wasi3_stream_drop_readable", vec![], vec![I32], vec![], None, None),
            Builtin::StreamDropWritable(_) => direct("ts_wasi3_stream_drop_writable", vec![], vec![I32], vec![], None, None),
            Builtin::FutureDropReadable(_) => direct("ts_wasi3_future_drop_readable", vec![], vec![I32], vec![], None, None),
            Builtin::FutureDropWritable(_) => direct("ts_wasi3_future_drop_writable", vec![], vec![I32], vec![], None, None),
            Builtin::ErrorContextNew(opts) => {
                let mem = mem_of(self, opts)?;
                direct("ts_wasi3_error_context_new", vec![], vec![I32, I32], vec![I32], mem, None)
            }
            Builtin::ErrorContextDebugMessage(opts) => {
                let mem = mem_of(self, opts)?;
                let realloc = realloc_of(self, opts)?;
                if realloc.is_none() {
                    return Err(Refusal::at(at, "`error-context.debug-message` lowered without a `realloc`, which its string needs"));
                }
                direct("ts_wasi3_error_context_debug_message", vec![], vec![I32, I32], vec![], mem, realloc)
            }
            Builtin::ErrorContextDrop => direct("ts_wasi3_error_context_drop", vec![], vec![I32], vec![], None, None),
            Builtin::TaskReturn { result, opts } => {
                let mut params = Vec::new();
                if let Some(r) = result {
                    flatten_type(r, &mut params);
                }
                if params.len() > MAX_FLAT_PARAMS {
                    params = vec![I32];
                }
                let mem = mem_of(self, opts)?;
                let realloc = realloc_of(self, opts)?;
                Lowering { sym: String::new(), params, results: vec![], helper: "ts_wasi3_task_return", mem, realloc, body: Thunk::TaskReturn }
            }
        })
    }

    fn drop_thunk(&mut self, resource: u32, at: usize) -> WResult<Lowering> {
        let Some(info) = self.c.resources.get(resource as usize) else {
            return Err(Refusal::at(at, "a `resource.drop` of a resource nothing declared"));
        };
        let Some(iface) = &info.iface else {
            return Err(Refusal::at(at, format!("a `resource.drop` of `{}`, which no import declared", info.name)));
        };
        let (abi, short) = wasi_abi(iface, at)?;
        let name = format!("[resource-drop]{}", info.name);
        let Some(host) = super::host::find(abi, short, &name) else {
            return Err(Refusal::at(at, format!("`{iface}.{name}` is not a call this runtime hosts")));
        };
        let (params, results) = host.signature();
        Ok(Lowering {
            sym: String::new(),
            params,
            results,
            helper: host.symbol,
            mem: None,
            realloc: None,
            body: Thunk::Direct { immediates: Vec::new() },
        })
    }

    fn memory_sym(&self, m: u32, at: usize) -> WResult<String> {
        let (li, index) = self.alias_target(&self.c.core_memories, m, CoreSort::Memory, at)?;
        Ok(self.storage_sym(li, ExternKind::Memory, index))
    }

    /// The storage symbol prefix of a memory, table or global of a linked
    /// instance, following an import through to its owner.
    fn storage_sym(&self, li: usize, kind: ExternKind, index: u32) -> String {
        let inst = &self.out[li];
        let m = &inst.module;
        let imported = match kind {
            ExternKind::Memory => m.imported_memories,
            ExternKind::Table => m.imported_tables,
            ExternKind::Global => m.imported_globals,
            ExternKind::Func => 0,
        };
        if index < imported {
            match &inst.binds[import_position(m, kind, index)] {
                Bind::Memory(s) | Bind::Table(s) | Bind::Global(s) => return s.clone(),
                _ => {}
            }
        }
        let id = self.id(li);
        match kind {
            ExternKind::Memory => format!("ts.wasm.{id}.mem{index}"),
            ExternKind::Table => format!("ts.wasm.{id}.t{index}"),
            ExternKind::Global => format!("ts.wasm.{id}.g{index}"),
            ExternKind::Func => unreachable!(),
        }
    }

    /// Instantiating one module: every import bound against the argument
    /// instances, in the module's own import order.
    fn instantiate(&mut self, ci: usize, module: u32, args: &[(String, u32)], at: usize) -> WResult<()> {
        let Some(m) = self.c.modules.get(module as usize) else {
            return Err(Refusal::at(at, format!("an instantiation of module {module}, which this component does not have")));
        };
        let m = m.clone();
        let li = self.out.len();
        let mut binds = Vec::with_capacity(m.imports.len());
        for imp in &m.imports {
            let Some((_, arg)) = args.iter().find(|(n, _)| *n == imp.module) else {
                return Err(Refusal::at(imp.offset, format!("`{}.{}` imported and nothing named `{}` handed in", imp.module, imp.name, imp.module)));
            };
            let bind = match &imp.ty {
                ExternTy::Func(t) => {
                    let want = m.types.get(*t as usize).cloned().unwrap_or_default();
                    let (sym, got) = self.core_export_func(*arg, &imp.name, imp.offset)?;
                    if got != want {
                        return Err(Refusal::at(imp.offset, format!("`{}.{}` imported with a type its export does not have", imp.module, imp.name)));
                    }
                    Bind::Func(sym)
                }
                ExternTy::Memory(want) => {
                    let (oli, idx) = self.core_export(*arg, &imp.name, CoreSort::Memory, imp.offset)?;
                    let have = self.out[oli].module.memory_at(idx).ok_or_else(|| Refusal::at(imp.offset, "a memory export the module does not have"))?;
                    limits_ok(&have, want, imp.offset, "memory")?;
                    Bind::Memory(self.storage_sym(oli, ExternKind::Memory, idx))
                }
                ExternTy::Table(t, want) => {
                    let (oli, idx) = self.core_export(*arg, &imp.name, CoreSort::Table, imp.offset)?;
                    let (ht, have) = self.out[oli].module.table_at(idx).ok_or_else(|| Refusal::at(imp.offset, "a table export the module does not have"))?;
                    if ht != *t {
                        return Err(Refusal::at(imp.offset, "a table imported with an element type its export does not have"));
                    }
                    limits_ok(&have, want, imp.offset, "table")?;
                    Bind::Table(self.storage_sym(oli, ExternKind::Table, idx))
                }
                ExternTy::Global(t, mutable) => {
                    let (oli, idx) = self.core_export(*arg, &imp.name, CoreSort::Global, imp.offset)?;
                    let (ht, hm) = self.out[oli].module.global_ty(idx).ok_or_else(|| Refusal::at(imp.offset, "a global export the module does not have"))?;
                    if ht != *t || hm != *mutable {
                        return Err(Refusal::at(imp.offset, "a global imported with a type its export does not have"));
                    }
                    Bind::Global(self.storage_sym(oli, ExternKind::Global, idx))
                }
            };
            binds.push(bind);
        }
        self.out.push(LinkedInstance { module: m, binds, elems_from: Vec::new(), lowers: Vec::new(), entry: None, hidden: true });
        self.inst_of[ci] = Some(li);
        Ok(())
    }

    /// Every active element segment aimed at an imported table, moved to
    /// the table's owner with its entries resolved to symbols.
    fn move_elems(&mut self) -> WResult<()> {
        for li in 0..self.out.len() {
            let m = self.out[li].module.clone();
            for e in &m.elems {
                let Some(off) = e.offset else { continue };
                if e.table >= m.imported_tables {
                    continue;
                }
                let ConstExpr::I32(at) = off else {
                    return Err(Refusal::at(0, "an element segment into an imported table whose offset is not a constant"));
                };
                let prefix = match &self.out[li].binds[import_position(&m, ExternKind::Table, e.table)] {
                    Bind::Table(s) => s.clone(),
                    _ => continue,
                };
                let mut entries = Vec::with_capacity(e.funcs.len());
                for f in &e.funcs {
                    if *f == u32::MAX {
                        entries.push(None);
                        continue;
                    }
                    entries.push(Some(self.func_in(li, *f, 0)?));
                }
                // The prefix names the owner and its table index.
                let Some((owner, table)) = parse_table_prefix(&prefix, self.base) else {
                    return Err(Refusal::at(0, "an element segment into a table this component does not own"));
                };
                self.out[owner].elems_from.push(ForeignElem { table, offset: i64::from(at), entries });
            }
        }
        Ok(())
    }
}

/// `ts.wasm.{id}.t{k}` back to the instance and the table.
fn parse_table_prefix(prefix: &str, base: u32) -> Option<(usize, u32)> {
    let rest = prefix.strip_prefix("ts.wasm.")?;
    let (id, t) = rest.split_once(".t")?;
    let id: u32 = id.parse().ok()?;
    let k: u32 = t.parse().ok()?;
    Some(((id - base) as usize, k))
}

/// The position of the `index`-th import of `kind` in the module's import
/// list, which is where its bind sits.
pub fn import_position(m: &Module, kind: ExternKind, index: u32) -> usize {
    let mut seen = 0;
    for (i, imp) in m.imports.iter().enumerate() {
        let k = match imp.ty {
            ExternTy::Func(_) => ExternKind::Func,
            ExternTy::Table(..) => ExternKind::Table,
            ExternTy::Memory(_) => ExternKind::Memory,
            ExternTy::Global(..) => ExternKind::Global,
        };
        if k == kind {
            if seen == index {
                return i;
            }
            seen += 1;
        }
    }
    usize::MAX
}

fn limits_ok(have: &Limits, want: &Limits, at: usize, what: &str) -> WResult<()> {
    if have.index64 != want.index64 || have.shared != want.shared {
        return Err(Refusal::at(at, format!("a {what} imported with an address width its export does not have")));
    }
    if have.min < want.min {
        return Err(Refusal::at(at, format!("a {what} imported larger than its export")));
    }
    if let Some(wm) = want.max {
        match have.max {
            Some(hm) if hm <= wm => {}
            _ => return Err(Refusal::at(at, format!("a {what} imported with a maximum its export does not keep"))),
        }
    }
    Ok(())
}

/// Every core instance bound, in the order the component instantiates
/// them, with `base` the id the first will carry.
pub fn link(c: &Component, base: u32) -> WResult<Linked> {
    let mut l = Linker {
        c,
        base,
        inst_of: vec![None; c.core_instances.len()],
        out: Vec::new(),
        lowers: Vec::new(),
        thunk_of: vec![None; c.core_funcs.len()],
    };
    for (ci, inst) in c.core_instances.iter().enumerate() {
        if let CoreInst::Instantiate { module, args, offset } = inst {
            l.instantiate(ci, *module, args, *offset)?;
        }
    }
    l.move_elems()?;

    // The primary is the instance whose exports the component exports
    // reach: the one carrying `wasi:cli/run` or `wasi:http/handler`, or
    // failing that the first module that is not one of the linker's own.
    let mut primary = None;
    let mut entry = None;
    for (name, s, idx) in &c.exports {
        if *s != Sort::Instance {
            continue;
        }
        let Some((short, _)) = iface_parts(name) else { continue };
        let (kind, fname) = match short {
            "cli/run" => (EntryKind::Run, "run"),
            "http/handler" => (EntryKind::Handle, "handle"),
            _ => continue,
        };
        let Def::Func(f) = instance_export(c, *idx, fname, Sort::Func, 0)? else { continue };
        let CFunc::Lift { core, ty, opts, offset } = f else {
            return Err(Refusal::at(0, format!("a `{fname}` that is not a lifted core function")));
        };
        let shape_ok = match kind {
            EntryKind::Run => ty.params.is_empty() && matches!(ty.result, Some(CTy::Result(None, None))),
            EntryKind::Handle => {
                matches!(ty.params.as_slice(), [CTy::Own(_)])
                    && matches!(&ty.result, Some(CTy::Result(Some(ok), Some(err))) if matches!(**ok, CTy::Own(_)) && matches!(**err, CTy::Variant(_)))
            }
        };
        if !shape_ok {
            let want = match kind {
                EntryKind::Run => "func() -> result",
                EntryKind::Handle => "func(request) -> result<response, error-code>",
            };
            return Err(Refusal::at(offset, format!("a `{fname}` whose type is not `{want}`")));
        }
        let (sym, got) = l.core_func_sym(core, offset)?;
        let lift = if !opts.is_async {
            Lift::Sync
        } else {
            match opts.callback {
                Some(cb) => Lift::Callback(l.core_func_sym(cb, offset)?.0),
                None => Lift::Stackful,
            }
        };
        let want = match &lift {
            Lift::Sync => flatten_lift(&ty),
            Lift::Stackful => flatten_lift_async(&ty, false),
            Lift::Callback(_) => flatten_lift_async(&ty, true),
        };
        if got != want {
            return Err(Refusal::at(offset, format!("`{fname}` lifted from a core function of the wrong type")));
        }
        if opts.is_async && opts.post_return.is_some() {
            return Err(Refusal::at(offset, "a `post-return` on an async lift, which the component model forbids"));
        }
        let post = match opts.post_return {
            Some(f) => Some(l.core_func_sym(f, offset)?.0),
            None => None,
        };
        let mem = match opts.memory {
            Some(m) => Some(l.memory_sym(m, offset)?),
            None => None,
        };
        let realloc = match opts.realloc {
            Some(f) => Some(l.core_func_sym(f, offset)?.0),
            None => None,
        };
        // A synchronous `handle` answers a pointer into its memory, which
        // the host has to be told; an async one answers through
        // `task.return`, and needs nothing.
        if kind == EntryKind::Handle && matches!(lift, Lift::Sync) && mem.is_none() {
            return Err(Refusal::at(offset, "a `handle` lifted without a memory, which its result is read from"));
        }
        entry = Some(Entry { kind, run: sym, post_return: post, lift, mem, realloc });
        // Which instance owns the core function is which the export names.
        if let Some(CoreFn::Export { inst, .. }) = c.core_funcs.get(core as usize) {
            primary = l.inst_of.get(*inst as usize).copied().flatten();
        }
    }
    let Some(primary) = primary.or_else(|| l.out.iter().position(|i| !i.module.exports.is_empty())) else {
        return Err(Refusal::at(0, "a component instantiating no module"));
    };
    let lowers = std::mem::take(&mut l.lowers);
    let mut linked = Linked { instances: l.out, primary };
    let p = &mut linked.instances[primary];
    p.lowers = lowers;
    p.entry = entry;
    p.hidden = false;
    Ok(linked)
}

/// What a plain core module's imports are bound to: preview 1's calls by
/// name, `wasi.thread-spawn` to the thread entry the emitter writes, a
/// shared memory to storage the instance makes itself, since a threaded
/// build imports its memory for the host to hand every thread, and any
/// other function or memory to the module its name is a specifier for,
/// which the loader resolves.
pub fn link_module(m: &Module, id: u32) -> WResult<Vec<Bind>> {
    let mut binds = Vec::with_capacity(m.imports.len());
    let mut memories = 0;
    for i in &m.imports {
        let ExternTy::Func(t) = i.ty else {
            if let ExternTy::Memory(l) = i.ty {
                if l.shared {
                    binds.push(Bind::Memory(format!("ts.wasm.{id}.mem{memories}")));
                } else {
                    binds.push(Bind::Unbound { module: i.module.clone(), name: i.name.clone() });
                }
                memories += 1;
                continue;
            }
            let what = match i.ty {
                ExternTy::Table(..) => "table",
                _ => "global",
            };
            return Err(Refusal::at(i.offset, format!("an imported {what}: this compiler builds a module's own {what} only")));
        };
        if i.module == "wasi" && i.name == "thread-spawn" {
            let want = FuncTy { params: vec![ValTy::I32], results: vec![ValTy::I32] };
            if m.types.get(t as usize) != Some(&want) {
                return Err(Refusal::at(i.offset, "`wasi.thread-spawn` imported with a signature it does not have"));
            }
            binds.push(Bind::Func(format!("ts.wasm.{id}.spawn")));
            continue;
        }
        if !super::host::is_preview1(&i.module) {
            binds.push(Bind::Unbound { module: i.module.clone(), name: i.name.clone() });
            continue;
        }
        let Some(call) = super::host::find(super::host::Abi::P1, &i.module, &i.name) else {
            return Err(Refusal::at(i.offset, format!("`{}.{}` is not a call preview 1 has", i.module, i.name)));
        };
        let (params, results) = call.signature();
        let want = m.types.get(t as usize);
        if want.is_none_or(|w| w.params != params || w.results != results) {
            return Err(Refusal::at(i.offset, format!("`{}.{}` is imported with a signature preview 1 does not give it", i.module, i.name)));
        }
        binds.push(Bind::Host(call));
    }
    Ok(binds)
}

/// The thunks, as IR: one function per lowering with the core signature the
/// module calls, loading the memory it was lowered with and calling the
/// helper with it and the realloc in front of the arguments, in whichever
/// shape the lowering asked for.
pub fn lowering_ir(inst: &Instance, e: &mut Emitted) -> String {
    let mut out = String::new();
    for l in &inst.lowers {
        let params: Vec<String> = l.params.iter().enumerate().map(|(i, p)| format!("{} %a{i}", p.ll())).collect();
        let ret = match l.results.first() {
            None => "void".to_string(),
            Some(r) => r.ll().to_string(),
        };
        let _ = writeln!(out, "\ndefine internal {ret} @{}({}) #3 {{\nentry:", l.sym, params.join(", "));
        let mem = match &l.mem {
            Some(s) => {
                let _ = writeln!(out, "  %m = load ptr, ptr @{s}");
                "%m".to_string()
            }
            None => "null".to_string(),
        };
        let realloc = match &l.realloc {
            Some(s) => format!("@{s}"),
            None => "null".to_string(),
        };
        e.rt_used.insert(l.helper);
        let head = vec![format!("ptr {mem}"), format!("ptr {realloc}")];
        let own: Vec<String> = l.params.iter().enumerate().map(|(i, p)| format!("{} %a{i}", p.ll())).collect();
        match &l.body {
            Thunk::Direct { immediates } => {
                let mut args = head;
                args.extend(immediates.iter().map(|i| format!("i32 {i}")));
                args.extend(own);
                call_and_return(&mut out, &ret, l.helper, &args);
            }
            Thunk::Blocking => {
                let mut args = head;
                args.extend(own);
                let _ = writeln!(out, "  %s = call i32 @{}({})", l.helper, args.join(", "));
                e.rt_used.insert("ts_wasi3_block");
                let _ = writeln!(out, "  call void @ts_wasi3_block(ptr {mem}, ptr {realloc}, i32 %s)");
                let _ = writeln!(out, "  ret void");
            }
            Thunk::TaskReturn => {
                let n = l.params.len();
                let _ = writeln!(out, "  %vals = alloca [{} x i64]", n.max(1));
                for (i, p) in l.params.iter().enumerate() {
                    let _ = writeln!(out, "  %slot{i} = getelementptr i64, ptr %vals, i64 {i}");
                    let v = widen_to_i64(&mut out, *p, &format!("%a{i}"), &format!("w{i}"));
                    let _ = writeln!(out, "  store i64 {v}, ptr %slot{i}");
                }
                let _ = writeln!(out, "  call void @{}(ptr {mem}, ptr {realloc}, i32 {n}, ptr %vals)", l.helper);
                let _ = writeln!(out, "  ret void");
            }
            Thunk::Async(a) => {
                let values = a.helper_params.len() - usize::from(a.helper_retptr);
                let has_retptr = l.params.len() == if a.spilled.is_some() { 2 } else { values + 1 };
                let retptr = if has_retptr { format!("%a{}", l.params.len() - 1) } else { String::new() };
                let mut args = head;
                match &a.spilled {
                    Some(types) => {
                        let record = CTy::Tuple(types.clone());
                        e.rt_used.insert("ts_wasi3_args");
                        let _ = writeln!(out, "  %base = call ptr @ts_wasi3_args(ptr {mem}, ptr {realloc}, i32 %a0, i32 {})", elem_size(&record));
                        let mut lift = Lifter { out: &mut out, n: 0 };
                        let mut off = 0;
                        for t in types {
                            off = align_to(off, alignment(t));
                            for (ty, name) in lift.value(t, off) {
                                args.push(format!("{} {name}", ty.ll()));
                            }
                            off += elem_size(t);
                        }
                    }
                    None => args.extend(own.iter().take(values).cloned()),
                }
                if a.helper_retptr {
                    args.push(format!("i32 {retptr}"));
                }
                if a.status {
                    let _ = writeln!(out, "  %s = call i32 @{}({})", l.helper, args.join(", "));
                    let _ = writeln!(out, "  ret i32 %s");
                } else if let Some((ty, width)) = a.store {
                    let _ = writeln!(out, "  %v = call {} @{}({})", ty.ll(), l.helper, args.join(", "));
                    let w = widen_to_i64(&mut out, ty, "%v", "w");
                    e.rt_used.insert("ts_wasi3_store");
                    let _ = writeln!(out, "  call void @ts_wasi3_store(ptr {mem}, ptr {realloc}, i32 {retptr}, i64 {w}, i32 {width})");
                    let _ = writeln!(out, "  ret i32 2");
                } else {
                    let _ = writeln!(out, "  call void @{}({})", l.helper, args.join(", "));
                    let _ = writeln!(out, "  ret i32 2");
                }
            }
        }
        let _ = writeln!(out, "}}");
        e.unwinds = true;
    }
    if let Some(entry) = &inst.entry {
        entry_ir(inst, entry, e, &mut out);
    }
    out
}

/// The driver of a component's entry: what `WASI.start` or `WASI.handle`
/// calls. A `run` takes nothing and answers through the process's exit
/// status; a `handle` takes the program's `Request`, made into the
/// resource the export takes by `ts_wasi3_http_begin`, and answers the
/// promise `ts_wasi3_http_end` makes of what the export returned.
///
/// Either way the export is driven to its end here: called once for a
/// synchronous lift, called and then waited for through the built-ins for
/// a stackful one, and called and then fed events until it exits for a
/// callback one.
fn entry_ir(inst: &Instance, entry: &Entry, e: &mut Emitted, out: &mut String) {
    let handle = entry.kind == EntryKind::Handle;
    let sym = if handle { inst.handle_symbol() } else { inst.run_symbol() };
    e.rt_used.insert("ts_wasi3_task_enter");
    e.rt_used.insert("ts_wasi3_task_leave");
    let (mem, realloc) = if handle {
        e.rt_used.insert("ts_wasi3_http_begin");
        e.rt_used.insert("ts_wasi3_http_end");
        let mem = if entry.mem.is_some() { "%m".to_string() } else { "null".to_string() };
        (mem, entry.realloc.as_deref().map_or("null".to_string(), |r| format!("@{r}")))
    } else {
        e.rt_used.insert("ts_wasi2_exit_exit");
        ("null".to_string(), "null".to_string())
    };
    if handle {
        let _ = writeln!(out, "\ndefine internal ptr @{sym}(ptr %req) #3 {{\nentry:");
        if let Some(m) = &entry.mem {
            let _ = writeln!(out, "  %m = load ptr, ptr @{m}");
        }
        let _ = writeln!(out, "  call void @ts_wasi3_task_enter(ptr null, ptr null)");
        let _ = writeln!(out, "  %h = call i32 @ts_wasi3_http_begin(ptr {mem}, ptr {realloc}, ptr %req)");
    } else {
        let _ = writeln!(out, "\ndefine internal void @{sym}() #3 {{\nentry:");
        let _ = writeln!(out, "  call void @ts_wasi3_task_enter(ptr null, ptr null)");
    }
    let arg = if handle { "i32 %h" } else { "" };
    match &entry.lift {
        Lift::Sync => {
            let _ = writeln!(out, "  %r = call i32 @{}({arg})", entry.run);
            if let Some(post) = &entry.post_return {
                let _ = writeln!(out, "  call void @{post}(i32 %r)");
            }
        }
        Lift::Stackful => {
            e.rt_used.insert("ts_wasi3_task_result");
            let _ = writeln!(out, "  call void @{}({arg})", entry.run);
            if !handle {
                let _ = writeln!(out, "  %r = call i32 @ts_wasi3_task_result(ptr null, ptr null)");
            }
        }
        Lift::Callback(cb) => {
            // The export answers a code, and the callback is called with
            // each event until it answers `EXIT`.
            e.rt_used.insert("ts_wasi3_task_result");
            e.rt_used.insert("ts_wasi3_callback_event");
            let _ = writeln!(out, "  %out = alloca [2 x i32]");
            let _ = writeln!(out, "  %c0 = call i32 @{}({arg})", entry.run);
            let _ = writeln!(out, "  br label %loop");
            let _ = writeln!(out, "loop:");
            let _ = writeln!(out, "  %code = phi i32 [ %c0, %entry ], [ %cn, %turn ]");
            let _ = writeln!(out, "  %exit = icmp eq i32 %code, 0");
            let _ = writeln!(out, "  br i1 %exit, label %done, label %turn");
            let _ = writeln!(out, "turn:");
            let _ = writeln!(out, "  %ev = call i32 @ts_wasi3_callback_event(ptr null, ptr null, i32 %code, ptr %out)");
            let _ = writeln!(out, "  %p1 = load i32, ptr %out");
            let _ = writeln!(out, "  %p2p = getelementptr i32, ptr %out, i64 1");
            let _ = writeln!(out, "  %p2 = load i32, ptr %p2p");
            let _ = writeln!(out, "  %cn = call i32 @{cb}(i32 %ev, i32 %p1, i32 %p2)");
            let _ = writeln!(out, "  br label %loop");
            let _ = writeln!(out, "done:");
            if !handle {
                let _ = writeln!(out, "  %r = call i32 @ts_wasi3_task_result(ptr null, ptr null)");
            }
        }
    }
    if handle {
        // A synchronous lift answered a pointer to its result; an async one
        // answered through `task.return`, which `_end` reads.
        let (sync, result) = if matches!(entry.lift, Lift::Sync) { ("1", "%r") } else { ("0", "0") };
        let _ = writeln!(out, "  %p = call ptr @ts_wasi3_http_end(ptr {mem}, ptr {realloc}, i32 {sync}, i32 {result})");
        let _ = writeln!(out, "  call void @ts_wasi3_task_leave(ptr null, ptr null)");
        let _ = writeln!(out, "  ret ptr %p");
    } else {
        let _ = writeln!(out, "  call void @ts_wasi3_task_leave(ptr null, ptr null)");
        let _ = writeln!(out, "  %bad = icmp ne i32 %r, 0");
        let _ = writeln!(out, "  br i1 %bad, label %fail, label %ok");
        let _ = writeln!(out, "fail:");
        let _ = writeln!(out, "  call void @ts_wasi2_exit_exit(ptr null, ptr null, i32 1)");
        let _ = writeln!(out, "  unreachable");
        let _ = writeln!(out, "ok:");
        let _ = writeln!(out, "  ret void");
    }
    let _ = writeln!(out, "}}");
    e.unwinding.push(sym);
    e.unwinds = true;
}

fn call_and_return(out: &mut String, ret: &str, helper: &str, args: &[String]) {
    if ret == "void" {
        let _ = writeln!(out, "  call void @{helper}({})", args.join(", "));
        let _ = writeln!(out, "  ret void");
    } else {
        let _ = writeln!(out, "  %r = call {ret} @{helper}({})", args.join(", "));
        let _ = writeln!(out, "  ret {ret} %r");
    }
}

/// A core value as the `i64` a slot holds: integers widened without sign,
/// floats by their bits.
fn widen_to_i64(out: &mut String, ty: ValTy, v: &str, name: &str) -> String {
    match ty {
        ValTy::I64 => v.to_string(),
        ValTy::I32 => {
            let _ = writeln!(out, "  %{name} = zext i32 {v} to i64");
            format!("%{name}")
        }
        ValTy::F32 => {
            let _ = writeln!(out, "  %{name}b = bitcast float {v} to i32");
            let _ = writeln!(out, "  %{name} = zext i32 %{name}b to i64");
            format!("%{name}")
        }
        ValTy::F64 => {
            let _ = writeln!(out, "  %{name} = bitcast double {v} to i64");
            format!("%{name}")
        }
        _ => v.to_string(),
    }
}

/// A value's flat words lifted out of memory: what an async lowering does
/// with parameters that spilled to a record behind one pointer.
///
/// Every load is of a fixed offset within the record, so a variant's cases
/// are all loaded and the discriminant picks between them with a `select`,
/// which reads only bytes the record has whichever case it holds.
struct Lifter<'a> {
    out: &'a mut String,
    n: usize,
}

impl Lifter<'_> {
    fn tmp(&mut self) -> String {
        self.n += 1;
        format!("%l{}", self.n)
    }

    fn load(&mut self, ll: &str, off: u32) -> String {
        let p = self.tmp();
        let _ = writeln!(self.out, "  {p} = getelementptr i8, ptr %base, i32 {off}");
        let v = self.tmp();
        let _ = writeln!(self.out, "  {v} = load {ll}, ptr {p}, align 1");
        v
    }

    fn load_int(&mut self, bytes: u32, off: u32, signed: bool) -> String {
        if bytes == 4 {
            return self.load("i32", off);
        }
        let narrow = self.load(if bytes == 1 { "i8" } else { "i16" }, off);
        let v = self.tmp();
        let _ = writeln!(self.out, "  {v} = {} i{} {narrow} to i32", if signed { "sext" } else { "zext" }, bytes * 8);
        v
    }

    /// The flat words of a value of `t` at `off`, in the record.
    fn value(&mut self, t: &CTy, off: u32) -> Vec<(ValTy, String)> {
        match t {
            CTy::Bool | CTy::U8 => vec![(ValTy::I32, self.load_int(1, off, false))],
            CTy::S8 => vec![(ValTy::I32, self.load_int(1, off, true))],
            CTy::U16 => vec![(ValTy::I32, self.load_int(2, off, false))],
            CTy::S16 => vec![(ValTy::I32, self.load_int(2, off, true))],
            CTy::U32 | CTy::S32 | CTy::Char => vec![(ValTy::I32, self.load("i32", off))],
            CTy::U64 | CTy::S64 => vec![(ValTy::I64, self.load("i64", off))],
            CTy::F32 => vec![(ValTy::F32, self.load("float", off))],
            CTy::F64 => vec![(ValTy::F64, self.load("double", off))],
            CTy::String | CTy::List(_) => vec![(ValTy::I32, self.load("i32", off)), (ValTy::I32, self.load("i32", off + 4))],
            CTy::FixedList(t, n) => {
                let mut v = Vec::new();
                for i in 0..*n {
                    v.extend(self.value(t, off + i * elem_size(t)));
                }
                v
            }
            CTy::Record(fs) | CTy::Tuple(fs) => {
                let mut v = Vec::new();
                let mut at = off;
                for f in fs {
                    at = align_to(at, alignment(f));
                    v.extend(self.value(f, at));
                    at += elem_size(f);
                }
                v
            }
            CTy::Flags(n) => vec![(ValTy::I32, self.load_int(flags_size(*n), off, false))],
            CTy::Enum(n) => vec![(ValTy::I32, self.load_int(discriminant_size(*n), off, false))],
            CTy::Own(_) | CTy::Borrow(_) | CTy::Resource(_) | CTy::Stream(_) | CTy::Future(_) | CTy::ErrorContext => {
                vec![(ValTy::I32, self.load("i32", off))]
            }
            CTy::Variant(cases) => self.variant(t, cases.iter().map(|c| c.as_ref()).collect(), off),
            CTy::Option(inner) => self.variant(t, vec![None, Some(&**inner)], off),
            CTy::Result(ok, err) => self.variant(t, vec![ok.as_deref(), err.as_deref()], off),
        }
    }

    fn variant(&mut self, whole: &CTy, cases: Vec<Option<&CTy>>, off: u32) -> Vec<(ValTy, String)> {
        let n = cases.len() as u32;
        let disc_size = discriminant_size(n);
        let disc = self.load_int(disc_size, off, false);
        let payload_align = cases.iter().flatten().map(|t| alignment(t)).max().unwrap_or(1);
        let payload_off = off + align_to(disc_size, payload_align);
        let mut shape = Vec::new();
        flatten_type(whole, &mut shape);
        let mut result = vec![(ValTy::I32, disc.clone())];
        let loaded: Vec<Option<Vec<(ValTy, String)>>> = cases.iter().map(|c| c.map(|t| self.value(t, payload_off))).collect();
        for (k, want) in shape.iter().enumerate().skip(1) {
            let slot = k - 1;
            let mut acc: Option<String> = None;
            for (c, vals) in loaded.iter().enumerate() {
                let Some(vals) = vals else { continue };
                let Some((ty, name)) = vals.get(slot) else { continue };
                let v = self.convert(*ty, *want, name);
                acc = Some(match acc {
                    None => v,
                    Some(prev) => {
                        let is = self.tmp();
                        let _ = writeln!(self.out, "  {is} = icmp eq i32 {disc}, {c}");
                        let sel = self.tmp();
                        let _ = writeln!(self.out, "  {sel} = select i1 {is}, {} {v}, {} {prev}", want.ll(), want.ll());
                        sel
                    }
                });
            }
            let zero = if *want == ValTy::F32 || *want == ValTy::F64 { "0.0" } else { "0" };
            result.push((*want, acc.unwrap_or_else(|| zero.to_string())));
        }
        result
    }

    /// A case's word as the joined type its slot has.
    fn convert(&mut self, from: ValTy, to: ValTy, v: &str) -> String {
        if from == to {
            return v.to_string();
        }
        match (from, to) {
            (ValTy::F32, ValTy::I32) => {
                let t = self.tmp();
                let _ = writeln!(self.out, "  {t} = bitcast float {v} to i32");
                t
            }
            (ValTy::I32, ValTy::I64) => {
                let t = self.tmp();
                let _ = writeln!(self.out, "  {t} = zext i32 {v} to i64");
                t
            }
            (ValTy::F32, ValTy::I64) => {
                let b = self.tmp();
                let _ = writeln!(self.out, "  {b} = bitcast float {v} to i32");
                let t = self.tmp();
                let _ = writeln!(self.out, "  {t} = zext i32 {b} to i64");
                t
            }
            (ValTy::F64, ValTy::I64) => {
                let t = self.tmp();
                let _ = writeln!(self.out, "  {t} = bitcast double {v} to i64");
                t
            }
            _ => v.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_variant_flattens_to_its_join() {
        // `result<u64, string>`: a discriminant, then the join of `[i64]`
        // and `[i32, i32]`, position by position.
        let t = CTy::Result(Some(Box::new(CTy::U64)), Some(Box::new(CTy::String)));
        let mut out = Vec::new();
        flatten_type(&t, &mut out);
        assert_eq!(out, vec![ValTy::I32, ValTy::I64, ValTy::I32]);
    }

    #[test]
    fn a_wide_result_is_a_pointer_parameter_when_lowered() {
        let ft = CFuncTy { params: vec![CTy::Borrow(0), CTy::U64], result: Some(CTy::Result(Some(Box::new(CTy::List(Box::new(CTy::U8)))), None)), is_async: false };
        let flat = flatten_lower(&ft);
        assert_eq!(flat.params, vec![ValTy::I32, ValTy::I64, ValTy::I32]);
        assert!(flat.results.is_empty());
    }

    #[test]
    fn an_async_lower_spills_past_four_and_answers_a_status() {
        // `tcp-socket.connect(self, addr)`: thirteen flat words spill to one
        // pointer, the result takes a second, and the status comes back.
        let ipv4 = CTy::Record(vec![CTy::U16, CTy::Tuple(vec![CTy::U8; 4])]);
        let ipv6 = CTy::Record(vec![CTy::U16, CTy::U32, CTy::Tuple(vec![CTy::U16; 8]), CTy::U32]);
        let addr = CTy::Variant(vec![Some(ipv4), Some(ipv6)]);
        let ft = CFuncTy { params: vec![CTy::Borrow(0), addr], result: Some(CTy::Result(None, Some(Box::new(CTy::Enum(3))))), is_async: true };
        let flat = flatten_lower_async(&ft);
        assert_eq!(flat.params, vec![ValTy::I32, ValTy::I32]);
        assert_eq!(flat.results, vec![ValTy::I32]);
        // `wait-for(how-long: u64)`: one word stays flat, no result pointer.
        let ft = CFuncTy { params: vec![CTy::U64], result: None, is_async: true };
        let flat = flatten_lower_async(&ft);
        assert_eq!(flat.params, vec![ValTy::I64]);
        assert_eq!(flat.results, vec![ValTy::I32]);
    }

    #[test]
    fn sizes_and_alignments_are_the_canonical_abi_s() {
        let ipv4 = CTy::Record(vec![CTy::U16, CTy::Tuple(vec![CTy::U8; 4])]);
        let ipv6 = CTy::Record(vec![CTy::U16, CTy::U32, CTy::Tuple(vec![CTy::U16; 8]), CTy::U32]);
        let addr = CTy::Variant(vec![Some(ipv4), Some(ipv6)]);
        assert_eq!((elem_size(&addr), alignment(&addr)), (32, 4));
        // 0.3's `error-code`, a variant whose last case is `other(option<string>)`,
        // and a `result<_, error-code>` over it.
        let mut cases: Vec<Option<CTy>> = vec![None; 36];
        cases.push(Some(CTy::Option(Box::new(CTy::String))));
        let code = CTy::Variant(cases);
        assert_eq!((elem_size(&code), alignment(&code)), (16, 4));
        let res = CTy::Result(None, Some(Box::new(code)));
        assert_eq!((elem_size(&res), alignment(&res)), (20, 4));
        // 0.2's `error-code` is an enum, so the same result is two bytes.
        let res2 = CTy::Result(None, Some(Box::new(CTy::Enum(37))));
        assert_eq!((elem_size(&res2), alignment(&res2)), (2, 1));
        assert_eq!(elem_size(&CTy::Result(Some(Box::new(CTy::U64)), Some(Box::new(CTy::Enum(3))))), 16);
    }

    #[test]
    fn a_socket_address_is_twelve_words() {
        let ipv4 = CTy::Record(vec![CTy::U16, CTy::Tuple(vec![CTy::U8; 4])]);
        let ipv6 = CTy::Record(vec![CTy::U16, CTy::U32, CTy::Tuple(vec![CTy::U16; 8]), CTy::U32]);
        let addr = CTy::Variant(vec![Some(ipv4), Some(ipv6)]);
        let mut out = Vec::new();
        flatten_type(&addr, &mut out);
        assert_eq!(out.len(), 12);
        assert!(out.iter().all(|t| *t == ValTy::I32));
    }
}
