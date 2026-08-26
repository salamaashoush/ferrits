//! LLVM IR emission. All typing decisions were made in `infer.rs`; this file
//! only translates. Locals are `alloca` + load/store and `mem2reg` rebuilds
//! SSA, so there is no phi placement here outside `&&`/`||`/`?:`.

use std::collections::HashMap;
use std::fmt::Write as _;

use oxc_ast::ast::*;
use oxc_semantic::Semantic;
use oxc_span::{GetSpan, Span};
use oxc_syntax::node::NodeId;
use oxc_syntax::operator::{
    AssignmentOperator, BinaryOperator, LogicalOperator, UnaryOperator, UpdateOperator,
};
use oxc_syntax::symbol::SymbolId;

use crate::infer::{prop_name, Analysis, Error, FnSig, MATH_BINARY, MATH_UNARY};
use crate::ty::{Repr, Ty};

type R<T> = Result<T, Error>;

fn err<T>(span: Span, msg: impl Into<String>) -> R<T> {
    Err(Error { span, msg: msg.into() })
}

#[derive(Clone, Copy, Default)]
pub struct Opts {
    pub fast_math: bool,
}

#[derive(Clone)]
struct Val {
    v: String,
    ty: Ty,
    repr: Repr,
}

impl Val {
    fn ll(&self) -> &'static str {
        self.ty.ll_repr(self.repr)
    }
    fn arg(&self) -> String {
        format!("{} {}", self.ll(), self.v)
    }
}

#[derive(Clone)]
struct Slot {
    /// Address of the value, or of the cell pointer when `boxed`.
    ptr: String,
    ty: Ty,
    repr: Repr,
    /// The variable lives in a heap cell shared with a closure, so `ptr` holds
    /// a pointer to the cell rather than the value.
    boxed: bool,
}

pub struct Lower<'a> {
    a: &'a Analysis,
    sem: &'a Semantic<'a>,
    opts: Opts,
    module_name: &'a str,
    out: String,
    globals_ir: String,
    body: String,
    allocas: String,
    tmp: u32,
    lbl: u32,
    uniq: u32,
    strs: u32,
    blk: String,
    terminated: bool,
    vars: HashMap<SymbolId, Slot>,
    /// Module-scope bindings, visible from every function including lambdas.
    globals: HashMap<SymbolId, Slot>,
    cur_ret: (Ty, Repr),
    cur_class: Option<String>,
    loops: Vec<(String, String, u32, usize)>,
    /// label -> (continue target, break target, try depth, finally depth)
    labels: HashMap<String, (String, String, u32, usize)>,
    pending_label: Option<String>,
    /// Set when a `break` targets the innermost breakable construct, so an
    /// exit block is only emitted when something can actually reach it.
    break_used: bool,
    try_depth: u32,
    /// Enclosing `finally` blocks, innermost last. Every exit from a `try`
    /// has to run these, so they are emitted inline at each exit point.
    finallys: Vec<&'a BlockStatement<'a>>,
    pending_finallys: Vec<&'a BlockStatement<'a>>,
    pending_patterns: Vec<(&'a BindingPattern<'a>, String, Ty, Repr)>,
    in_async: bool,
    intrinsics: std::collections::BTreeSet<&'static str>,
    interned: HashMap<String, String>,
    tbaa: HashMap<String, u32>,
    tbaa_defs: Vec<String>,
    this_slot: Option<Slot>,
    /// `%Env.N = type { ... }` definitions, emitted at module scope.
    env_defs: Vec<String>,
    /// Lifted lambdas and thunks, emitted at module scope.
    aux: String,
    /// Closure thunks generated for top-level functions used as values.
    thunks: HashMap<String, String>,
}

/// Everything that has to be swapped out while a nested function is emitted.
struct FnState {
    body: String,
    allocas: String,
    tmp: u32,
    blk: String,
    terminated: bool,
    vars: HashMap<SymbolId, Slot>,
    cur_ret: (Ty, Repr),
    cur_class: Option<String>,
    this_slot: Option<Slot>,
    loops: Vec<(String, String, u32, usize)>,
    try_depth: u32,
    finallys: usize,
}

const PRELUDE: &str = r#"%TsString = type { i32, i32, i64, ptr, ptr, ptr, i64 }
%TsClosure = type { ptr, ptr }
%TsArray = type { i32, i32, i64, i64, i64, ptr, ptr }

; `undefined` is the null pointer; `null` is this singleton, so the two compare
; unequal exactly as they do in JavaScript. It is shaped like a string with a
; count of zero, because a counted local of type `T | null` can hold it and
; releasing it has to do nothing rather than write through a one-byte global.
; The type has to be declared first: a struct used before it is defined is
; opaque, and an initialiser for it has the wrong number of elements.
@ts.null = internal unnamed_addr global %TsString { i32 0, i32 0, i64 0, ptr null, ptr null, ptr null, i64 0 }

declare ptr @ts_alloc(i64) nounwind
declare ptr @ts_str_concat(ptr, ptr) nounwind
declare i32 @ts_str_eq(ptr, ptr) nounwind
declare ptr @ts_num_to_str(double) nounwind
declare ptr @ts_int_to_str(i64) nounwind
declare ptr @ts_bool_to_str(i32) nounwind
declare ptr @ts_array_new(i64, i64, ptr) nounwind
declare ptr @ts_array_ensure(ptr, i64) nounwind
declare ptr @ts_array_push_slot(ptr) nounwind
declare void @ts_oob(i64, i64) noreturn nounwind cold memory(inaccessiblemem: readwrite)
declare i64 @ts_now_ms() nounwind
declare ptr @ts_handler_push() nounwind
declare void @ts_handler_pop() nounwind
declare ptr @ts_current_exc() nounwind
declare void @ts_throw(ptr) noreturn nounwind
declare i32 @_setjmp(ptr) returns_twice
declare ptr @ts_str_slice(ptr, double, double, i32) nounwind
declare ptr @ts_str_substring(ptr, double, double, i32) nounwind
declare double @ts_str_index_of(ptr, ptr, double) nounwind
declare double @ts_str_last_index_of(ptr, ptr) nounwind
declare i32 @ts_str_starts_with(ptr, ptr) nounwind
declare i32 @ts_str_ends_with(ptr, ptr) nounwind
declare i32 @ts_str_includes(ptr, ptr) nounwind
declare ptr @ts_str_upper(ptr) nounwind
declare ptr @ts_str_lower(ptr) nounwind
declare ptr @ts_str_trim(ptr, i32, i32) nounwind
declare ptr @ts_str_repeat(ptr, double) nounwind
declare ptr @ts_str_pad(ptr, double, ptr, i32) nounwind
declare ptr @ts_str_replace(ptr, ptr, ptr, i32) nounwind
declare double @ts_str_char_code_at(ptr, double) nounwind
declare ptr @ts_str_char_at(ptr, double) nounwind
declare i32 @ts_str_cmp(ptr, ptr) nounwind
declare i64 @ts_str_u16_len(ptr) nounwind
declare ptr @ts_str_chars(ptr) nounwind
declare double @ts_str_to_num(ptr) nounwind
declare double @ts_parse_int(ptr, double) nounwind
declare double @ts_parse_float(ptr) nounwind
declare ptr @ts_str_split(ptr, ptr) nounwind
declare ptr @ts_str_new_lit(ptr) nounwind
declare ptr @ts_num_to_fixed(double, double) nounwind
declare ptr @ts_array_join(ptr, ptr, i32) nounwind
declare ptr @ts_array_slice(ptr, double, double, i32) nounwind
declare ptr @ts_array_concat(ptr, ptr) nounwind
declare void @ts_array_reverse(ptr) nounwind
declare ptr @ts_array_pop_slot(ptr) nounwind
declare ptr @ts_array_shift_slot(ptr) nounwind
declare ptr @ts_array_unshift_slot(ptr) nounwind
declare void @ts_array_sort(ptr, ptr, i32) nounwind
declare ptr @ts_map_new(i32, ptr) nounwind
declare ptr @ts_map_slot(ptr, double, ptr) nounwind
declare ptr @ts_map_insert(ptr, double, ptr) nounwind
declare i32 @ts_map_delete(ptr, double, ptr) nounwind
declare void @ts_map_clear(ptr) nounwind
declare double @ts_map_size(ptr) nounwind
declare ptr @ts_map_keys(ptr) nounwind
declare ptr @ts_map_values(ptr) nounwind
declare ptr @ts_iter_new(ptr) nounwind
declare ptr @ts_iter_rest(ptr) nounwind
declare ptr @ts_iter_next_slot(ptr) nounwind
declare void @ts_array_adopt(ptr, ptr) nounwind
declare ptr @ts_argv() nounwind
declare ptr @ts_env() nounwind
declare void @ts_exit(double) noreturn nounwind
declare ptr @ts_cwd() nounwind
declare ptr @ts_read_file(ptr)
declare void @ts_write_file(ptr, ptr, i32)
declare i32 @ts_exists(ptr) nounwind
declare ptr @ts_readdir(ptr)
declare void @ts_mkdir(ptr, i32)
declare void @ts_unlink(ptr)
declare ptr @ts_path_join(ptr) nounwind
declare ptr @ts_basename(ptr) nounwind
declare ptr @ts_dirname(ptr) nounwind
declare ptr @ts_extname(ptr) nounwind
declare ptr @ts_platform() nounwind
declare void @ts_err_begin() nounwind
declare void @ts_err_end() nounwind
declare void @ts_init_argv(i32, ptr) nounwind
declare ptr @ts_closure_new(ptr, ptr) nounwind
declare ptr @ts_promise_new() nounwind
declare void @ts_promise_resolve(ptr, i64) nounwind
declare ptr @ts_promise_resolved(i64) nounwind
declare ptr @ts_promise_all(ptr)
declare ptr @ts_spawn(ptr, ptr) nounwind
declare i64 @ts_await(ptr)
declare void @ts_task_resolve(i64) nounwind
declare void @ts_run_loop()
declare ptr @ts_timer(double) nounwind
declare void @ts_set_timeout(ptr, double) nounwind
declare void @ts_resolve_f64(ptr, double) nounwind
declare void @ts_resolve_ptr(ptr, ptr) nounwind
declare void @ts_resolve_void(ptr) nounwind
declare void @ts_log_begin() nounwind
declare void @ts_log_end() nounwind
declare void @ts_log_str(ptr) nounwind
declare void @ts_log_num(double) nounwind
declare void @ts_log_int(i64) nounwind
declare void @ts_log_bool(i32) nounwind
"#;

pub fn lower<'a>(
    program: &'a Program<'a>,
    sem: &'a Semantic<'a>,
    a: &'a Analysis,
    module_name: &'a str,
    opts: Opts,
) -> R<String> {
    let mut l = Lower {
        a,
        sem,
        opts,
        module_name,
        out: String::new(),
        globals_ir: String::new(),
        body: String::new(),
        allocas: String::new(),
        tmp: 0,
        lbl: 0,
        uniq: 0,
        strs: 0,
        blk: "entry".into(),
        terminated: false,
        vars: HashMap::new(),
        globals: HashMap::new(),
        cur_ret: (Ty::Void, Repr::F64),
        cur_class: None,
        loops: Vec::new(),
        labels: HashMap::new(),
        pending_label: None,
        break_used: false,
        try_depth: 0,
        finallys: Vec::new(),
        pending_finallys: Vec::new(),
        pending_patterns: Vec::new(),
        in_async: false,
        intrinsics: Default::default(),
        interned: HashMap::new(),
        tbaa: HashMap::new(),
        tbaa_defs: Vec::new(),
        this_slot: None,
        env_defs: Vec::new(),
        aux: String::new(),
        thunks: HashMap::new(),
    };
    l.run(program)?;
    Ok(l.finish())
}

impl<'a> Lower<'a> {
    fn run(&mut self, program: &'a Program<'a>) -> R<()> {
        if self.a.builtin_error {
            self.gen_builtin_error();
        }
        self.declare_globals(&program.body)?;
        for stmt in &program.body {
            match stmt {
                Statement::FunctionDeclaration(f) => self.gen_fn_decl(f)?,
                Statement::ClassDeclaration(c) => self.gen_class(c)?,
                _ => {}
            }
        }
        self.gen_main(&program.body)
    }

    fn finish(self) -> String {
        let mut m = format!("; ModuleID = '{}'\n\n{PRELUDE}\n", self.module_name);
        for d in &self.env_defs {
            m.push_str(d);
        }
        for (i, sh) in self.a.shapes.iter().enumerate() {
            let fields: Vec<&str> = sh.fields.iter().map(|f| f.ty.ll_repr(f.repr)).collect();
            let _ = writeln!(m, "%S.{i} = type {{ {} }}", fields.join(", "));
        }
        for name in &self.a.class_order {
            let c = &self.a.classes[name];
            let mut fields: Vec<&str> = Vec::new();
            if c.polymorphic {
                fields.push("ptr");
            }
            fields.extend(c.fields.iter().map(|f| f.ty.ll_repr(f.repr)));
            let _ = writeln!(m, "%C.{} = type {{ {} }}", c.name, fields.join(", "));
        }
        // One vtable per class in a hierarchy; an override simply occupies the
        // slot its base assigned.
        for name in &self.a.class_order {
            let c = &self.a.classes[name];
            if !c.polymorphic || c.vslots.is_empty() {
                continue;
            }
            let entries: Vec<String> = c
                .vslots
                .iter()
                .map(|slot| match c.methods.get(slot) {
                    Some(sig) => format!("ptr {}", sig.ll_name),
                    None => "ptr null".to_string(),
                })
                .collect();
            let _ = writeln!(
                m,
                "@vt.{} = internal unnamed_addr constant [{} x ptr] [{}]",
                c.name,
                entries.len(),
                entries.join(", ")
            );
        }
        for i in &self.intrinsics {
            if *i == "__sat" {
                let _ = writeln!(m, "declare i64 @llvm.fptosi.sat.i64.f64(double)");
                continue;
            }
            let two = matches!(*i, "pow" | "minnum" | "maxnum");
            let _ = writeln!(
                m,
                "declare double @llvm.{i}.f64(double{})",
                if two { ", double" } else { "" }
            );
        }
        m.push('\n');
        m.push_str(&self.globals_ir);
        m.push('\n');
        m.push_str(&self.aux);
        m.push_str(&self.out);
        // No exceptions exist in this subset, so every function is nounwind;
        // that alone removes landing pads and lets LLVM sink calls freely.
        m.push_str("\nattributes #0 = { nounwind mustprogress }\n");
        m.push_str("\n!0 = !{!\"tsllvm\"}\n");
        m.push_str("!900 = !{i64 0, i64 4611686018427387904}\n");
        for d in &self.tbaa_defs {
            m.push_str(d);
        }
        m
    }

    // ------------------------------------------------------ IR plumbing

    fn t(&mut self) -> String {
        self.tmp += 1;
        format!("%t{}", self.tmp)
    }

    fn label(&mut self, stem: &str) -> String {
        self.lbl += 1;
        format!("{stem}.{}", self.lbl)
    }

    fn emit(&mut self, s: impl AsRef<str>) {
        if !self.terminated {
            let _ = writeln!(self.body, "  {}", s.as_ref());
        }
    }

    fn term(&mut self, s: impl AsRef<str>) {
        if !self.terminated {
            let _ = writeln!(self.body, "  {}", s.as_ref());
            self.terminated = true;
        }
    }

    fn place(&mut self, l: &str) {
        if !self.terminated {
            let _ = writeln!(self.body, "  br label %{l}");
        }
        let _ = writeln!(self.body, "{l}:");
        self.terminated = false;
        self.blk = l.to_string();
    }

    fn alloca(&mut self, name: &str, ll: &str) -> String {
        self.uniq += 1;
        let reg = format!("%{}.{}", sanitize(name), self.uniq);
        let _ = writeln!(self.allocas, "  {reg} = alloca {ll}");
        reg
    }

    fn load(&mut self, ptr: &str, ll: &str) -> String {
        let t = self.t();
        self.emit(format!("{t} = load {ll}, ptr {ptr}"));
        t
    }

    /// A TBAA scalar type node. Two accesses tagged with different nodes are
    /// guaranteed by the TypeScript type system never to alias: a `number[]`
    /// payload buffer and a class instance are separate allocations of
    /// unrelated types, and no expression in the subset can produce a pointer
    /// that is both. Giving LLVM that fact is what lets LICM hoist an array's
    /// length and data pointer out of a loop that also writes elements.
    fn tbaa(&mut self, name: &str) -> String {
        if let Some(n) = self.tbaa.get(name) {
            return format!("!{}", n + 1);
        }
        let n = self.tbaa.len() as u32;
        self.tbaa.insert(name.to_string(), n);
        let ty_id = n * 2 + 1;
        let tag_id = n * 2 + 2;
        self.tbaa_defs.push(format!("!{ty_id} = !{{!\"{name}\", !0}}\n"));
        self.tbaa_defs
            .push(format!("!{tag_id} = !{{!{ty_id}, !{ty_id}, i64 0}}\n"));
        format!("!{tag_id}")
    }

    fn tbaa_tag(&mut self, name: &str) -> String {
        let n = if let Some(n) = self.tbaa.get(name) {
            *n
        } else {
            self.tbaa(name);
            self.tbaa[name]
        };
        format!(", !tbaa !{}", n * 2 + 2)
    }

    fn intern(&mut self, s: &str) -> String {
        if let Some(g) = self.interned.get(s) {
            return g.clone();
        }
        let n = self.strs;
        self.strs += 1;
        let bytes = s.as_bytes();
        // A trailing NUL is not part of the string's length, but it lets the
        // runtime hand the bytes straight to C functions such as `strtod`.
        let _ = writeln!(
            self.globals_ir,
            "@.sdata.{n} = private unnamed_addr constant [{} x i8] c\"{}\\00\"",
            bytes.len() + 1,
            escape(bytes)
        );
        let _ = writeln!(
            self.globals_ir,
            // rc 0 marks the literal persistent: it lives in read-only memory,
            // so refcounting has to leave it alone rather than fault on it.
            "@.str.{n} = private unnamed_addr constant %TsString {{ i32 0, i32 0, i64 {}, ptr @.sdata.{n}, ptr null, ptr null, i64 {} }}",
            bytes.len(),
            s.encode_utf16().count()
        );
        let g = format!("@.str.{n}");
        self.interned.insert(s.to_string(), g.clone());
        g
    }

    fn ffast(&self) -> &'static str {
        if self.opts.fast_math { "reassoc nsz contract arcp " } else { "" }
    }
}

// ------------------------------------------------------------ conversions

impl<'a> Lower<'a> {
    fn coerce(&mut self, v: Val, want: Repr) -> Val {
        if !v.ty.is_num() || v.repr == want {
            return v;
        }
        let t = self.t();
        match want {
            Repr::F64 => self.emit(format!("{t} = sitofp i64 {} to double", v.v)),
            Repr::Int => {
                // Saturating, so an out-of-range double is a clamp rather than
                // poison. JS would truncate toward zero; both agree in range.
                self.intrinsics.insert("__sat");
                self.emit(format!("{t} = call i64 @llvm.fptosi.sat.i64.f64(double {})", v.v))
            }
        }
        Val { v: t, ty: v.ty, repr: want }
    }

    /// Converts a value to a target type. The only real work is `T | null`
    /// where `T` is not pointer-shaped: `number | null` has no spare bit
    /// pattern, so it is boxed. Pointer-shaped optionals are free.
    fn to_ty(&mut self, v: Val, want: &Ty, wr: Repr) -> Val {
        if matches!(want, Ty::Void | Ty::Never) {
            return v;
        }
        match v.ty {
            // A nullish value flowing into a slot that cannot hold one only
            // happens on a branch the condition has already excluded, but the
            // phi still needs a well-typed operand.
            Ty::Null if !want.is_opt() && !want.is_ptr() => {
                return Val { v: "zeroinitializer".into(), ty: want.clone(), repr: wr }
            }
            Ty::Undef if !want.is_opt() && !want.is_ptr() => {
                return Val { v: "zeroinitializer".into(), ty: want.clone(), repr: wr }
            }
            Ty::Null => return Val { v: "@ts.null".into(), ty: want.clone(), repr: wr },
            Ty::Undef => return Val { v: "null".into(), ty: want.clone(), repr: wr },
            _ => {}
        }
        match (want, &v.ty) {
            (Ty::Opt(inner, _), got) if !got.is_opt() => {
                if inner.is_ptr() {
                    Val { v: v.v, ty: want.clone(), repr: wr }
                } else {
                    // A box always holds the `double` form, so that boxing and
                    // unboxing agree regardless of how the source value was
                    // represented.
                    let val = self.coerce(v, Repr::F64);
                    let b = self.t();
                    self.emit(format!("{b} = call ptr @ts_alloc(i64 8)"));
                    self.emit(format!("store {} {}, ptr {b}", inner.ll_repr(Repr::F64), val.v));
                    Val { v: b, ty: want.clone(), repr: wr }
                }
            }
            (w, Ty::Opt(inner, _)) if !w.is_opt() => {
                if inner.is_ptr() {
                    Val { v: v.v, ty: w.clone(), repr: wr }
                } else {
                    let ll = inner.ll_repr(Repr::F64);
                    let u = self.load(&v.v.clone(), ll);
                    let out = Val { v: u, ty: w.clone(), repr: Repr::F64 };
                    self.coerce(out, wr)
                }
            }
            _ => self.coerce(v, wr),
        }
    }

    fn expr_as_ty(&mut self, e: &'a Expression<'a>, want: &Ty, wr: Repr) -> R<Val> {
        let v = self.expr(e)?;
        Ok(self.to_ty(v, want, wr))
    }

    fn expr_at(&mut self, e: &'a Expression<'a>) -> R<Val> {
        let want = self.a.repr_of(e);
        let v = self.expr(e)?;
        Ok(self.coerce(v, want))
    }

    fn as_repr(&mut self, e: &'a Expression<'a>, want: Repr) -> R<Val> {
        let v = self.expr(e)?;
        Ok(self.coerce(v, want))
    }

    fn ty_of(&self, e: &'a Expression<'a>) -> Ty {
        self.a.ty_of(e)
    }

    fn repr_of(&self, e: &'a Expression<'a>) -> Repr {
        self.a.repr_of(e)
    }

    fn module_of(&self, e: &'a Expression<'a>) -> Option<String> {
        let Expression::Identifier(id) = e else { return None };
        match self.sym_of(id) {
            Some(s) => self.a.namespaces.get(&s).cloned(),
            None => (id.name.as_str() == "process").then(|| "process".to_string()),
        }
    }

    fn sym_of(&self, id: &IdentifierReference<'_>) -> Option<SymbolId> {
        let rid = id.reference_id.get()?;
        self.sem.scoping().get_reference(rid).symbol_id()
    }

    fn to_string_val(&mut self, v: &Val, span: Span) -> R<String> {
        Ok(match (&v.ty, v.repr) {
            (Ty::Str, _) => v.v.clone(),
            (Ty::Num, Repr::Int) => {
                let r = self.t();
                self.emit(format!("{r} = call ptr @ts_int_to_str(i64 {})", v.v));
                r
            }
            (Ty::Num, Repr::F64) => {
                let r = self.t();
                self.emit(format!("{r} = call ptr @ts_num_to_str(double {})", v.v));
                r
            }
            (Ty::Bool, _) => {
                let z = self.t();
                self.emit(format!("{z} = zext i1 {} to i32", v.v));
                let r = self.t();
                self.emit(format!("{r} = call ptr @ts_bool_to_str(i32 {z})"));
                r
            }
            (t, _) => return err(span, format!("cannot convert `{t}` to a string")),
        })
    }

    fn concat(&mut self, a: &str, b: &str) -> String {
        let r = self.t();
        self.emit(format!("{r} = call ptr @ts_str_concat(ptr {a}, ptr {b})"));
        r
    }
}

// ------------------------------------------------------------- array access

impl<'a> Lower<'a> {
    fn array_len(&mut self, arr: &str) -> String {
        let p = self.t();
        self.emit(format!("{p} = getelementptr inbounds %TsArray, ptr {arr}, i32 0, i32 2"));
        let t = self.t();
        let tag = self.tbaa_tag("ts.array.header");
        self.emit(format!("{t} = load i64, ptr {p}{tag}, !range !900"));
        t
    }

    fn array_data(&mut self, arr: &str) -> String {
        let p = self.t();
        self.emit(format!("{p} = getelementptr inbounds %TsArray, ptr {arr}, i32 0, i32 5"));
        let t = self.t();
        let tag = self.tbaa_tag("ts.array.header");
        self.emit(format!("{t} = load ptr, ptr {p}{tag}"));
        t
    }

    fn elem_tbaa(&mut self, elem: &Ty, repr: Repr) -> String {
        let name = format!("ts.elem.{}", elem.ll_repr(repr));
        self.tbaa_tag(&name)
    }

    /// Pointer to `arr[idx]`. `checked` comes from the bounds-check-elimination
    /// pass: when the index is a loop counter bounded by this array's own
    /// `length`, no check is emitted at all and the access is a bare
    /// `getelementptr`, which is what makes the loop vectorisable.
    fn elem_ptr(
        &mut self,
        arr: &str,
        idx: &str,
        elem_ll: &str,
        checked: bool,
        growing: bool,
    ) -> String {
        if !checked {
            let d = self.array_data(arr);
            let p = self.t();
            self.emit(format!("{p} = getelementptr inbounds {elem_ll}, ptr {d}, i64 {idx}"));
            return p;
        }
        let len = self.array_len(arr);
        let inb = self.t();
        self.emit(format!("{inb} = icmp ult i64 {idx}, {len}"));

        if growing {
            let have = self.label("arr.have");
            let grow = self.label("arr.grow");
            let join = self.label("arr.join");
            self.term(format!("br i1 {inb}, label %{have}, label %{grow}"));
            self.place(&grow);
            let nd = self.t();
            self.emit(format!("{nd} = call ptr @ts_array_ensure(ptr {arr}, i64 {idx})"));
            let grow_blk = self.blk.clone();
            self.term(format!("br label %{join}"));
            self.place(&have);
            let d = self.array_data(arr);
            let have_blk = self.blk.clone();
            self.term(format!("br label %{join}"));
            self.place(&join);
            let data = self.t();
            self.emit(format!(
                "{data} = phi ptr [ {d}, %{have_blk} ], [ {nd}, %{grow_blk} ]"
            ));
            let p = self.t();
            self.emit(format!("{p} = getelementptr inbounds {elem_ll}, ptr {data}, i64 {idx}"));
            return p;
        }

        let ok = self.label("arr.ok");
        let oob = self.label("arr.oob");
        self.term(format!("br i1 {inb}, label %{ok}, label %{oob}"));
        self.place(&oob);
        self.emit(format!("call void @ts_oob(i64 {idx}, i64 {len})"));
        self.term("unreachable");
        self.place(&ok);
        let d = self.array_data(arr);
        let p = self.t();
        self.emit(format!("{p} = getelementptr inbounds {elem_ll}, ptr {d}, i64 {idx}"));
        p
    }

    fn index_slot(
        &mut self,
        m: &'a ComputedMemberExpression<'a>,
        node: NodeId,
        growing: bool,
    ) -> R<(String, Ty, Repr)> {
        let obj = self.expr(&m.object)?;
        let Ty::Array(elem) = obj.ty.clone() else {
            return err(m.span, format!("cannot index into `{}`", obj.ty));
        };
        let idx = self.as_repr(&m.expression, Repr::Int)?;
        let er = elem_repr_of(&elem);
        let checked = !self.a.unchecked.contains(&node);
        let ll = elem.ll_repr(er);
        let p = self.elem_ptr(&obj.v, &idx.v, ll, checked, growing && checked);
        Ok((p, *elem, er))
    }
}

fn elem_repr_of(t: &Ty) -> Repr {
    match t {
        Ty::Num => Repr::F64,
        _ => Repr::F64,
    }
}

// -------------------------------------------------------------- functions

impl<'a> Lower<'a> {
    fn declare_globals(&mut self, body: &'a [Statement<'a>]) -> R<()> {
        for stmt in body {
            let Statement::VariableDeclaration(decl) = stmt else { continue };
            for d in &decl.declarations {
                let BindingPattern::BindingIdentifier(id) = &d.id else { continue };
                let Some(sym) = id.symbol_id.get() else { continue };
                // Only bindings a function actually touches need module scope.
                if !self.a.captured.contains(&sym) {
                    continue;
                }
                let ty = self.a.var_ty[&sym].clone();
                let repr = self.a.var_repr.get(&sym).copied().unwrap_or(Repr::Int);
                let ll = ty.ll_repr(repr);
                let g = format!("@g.{}", sanitize(id.name.as_str()));
                let init = match ll {
                    "double" => "0.0",
                    _ => "zeroinitializer",
                };
                let _ = writeln!(self.globals_ir, "{g} = internal global {ll} {init}");
                self.globals.insert(sym, Slot { ptr: g, ty, repr, boxed: false });
            }
        }
        Ok(())
    }

    fn open_fn(&mut self) {
        self.body.clear();
        self.allocas.clear();
        self.tmp = 0;
        self.terminated = false;
        self.blk = "entry".into();
    }

    fn close_fn(&mut self, header: String, saved: String) {
        let allocas = std::mem::take(&mut self.allocas);
        let body = std::mem::take(&mut self.body);
        self.out = saved;
        let _ = writeln!(self.out, "{header} #0 {{");
        let _ = writeln!(self.out, "entry:");
        self.out.push_str(&allocas);
        self.out.push_str(&body);
        let _ = writeln!(self.out, "}}\n");
    }

    /// Defaults are evaluated in the callee, so a default may refer to an
    /// earlier parameter. A trailing `i32 %argc` tells the callee how many
    /// arguments the caller actually passed.
    fn bind_params_defaulted(
        &mut self,
        params: &'a FormalParameters<'a>,
        tys: &[Ty],
        reprs: &[Repr],
        min_args: usize,
    ) -> R<Vec<String>> {
        let mut decls = self.bind_params(params, tys, reprs);
        if min_args >= tys.len() {
            return Ok(decls);
        }
        decls.push("i32 %argc".to_string());
        for (i, p) in params.items.iter().enumerate() {
            if i < min_args {
                continue;
            }
            let BindingPattern::BindingIdentifier(id) = &p.pattern else { continue };
            let Some(sym) = id.symbol_id.get() else { continue };
            let slot = self.vars[&sym].clone();
            let use_default = self.label("arg.default");
            let have = self.label("arg.have");
            let c = self.t();
            self.emit(format!("{c} = icmp sle i32 %argc, {i}"));
            self.term(format!("br i1 {c}, label %{use_default}, label %{have}"));
            self.place(&use_default);
            let v = match &p.initializer {
                Some(e) => self.expr_as_ty(e, &slot.ty.clone(), slot.repr)?,
                // `x?: T` with no initialiser defaults to undefined.
                None => Val { v: "null".into(), ty: slot.ty.clone(), repr: slot.repr },
            };
            self.store(&slot, &v, "");
            self.term(format!("br label %{have}"));
            self.place(&have);
        }
        Ok(decls)
    }

    fn bind_params(
        &mut self,
        params: &'a FormalParameters<'a>,
        tys: &[Ty],
        reprs: &[Repr],
    ) -> Vec<String> {
        let mut decls = Vec::new();
        let mut binds = Vec::new();
        let mut patterns = Vec::new();
        for (i, ((p, ty), r)) in params.items.iter().zip(tys).zip(reprs).enumerate() {
            let ll = ty.ll_repr(*r);
            let BindingPattern::BindingIdentifier(id) = &p.pattern else {
                // A destructuring parameter takes the value under a synthetic
                // name and is unpacked in the prologue.
                let arg = format!("%arg.pat{i}");
                decls.push(format!("{ll} {arg}"));
                patterns.push((&p.pattern, arg, ty.clone(), *r));
                continue;
            };
            let name = id.name.as_str();
            let arg = format!("%arg.{}", sanitize(name));
            decls.push(format!("{ll} {arg}"));
            binds.push((id.symbol_id.get(), name.to_string(), arg, ty.clone(), *r, ll));
        }
        for (sym, name, arg, ty, r, ll) in binds {
            match sym {
                Some(s) => {
                    let slot = self.declare_local(s, &name, ty, r);
                    self.slot_store(&slot, &arg, "");
                }
                None => {
                    let slot = self.alloca(&name, ll);
                    self.emit(format!("store {ll} {arg}, ptr {slot}"));
                }
            }
        }
        self.pending_patterns = patterns
            .into_iter()
            .map(|(p, a, t, r)| (p, a, t, r))
            .collect();
        decls
    }

    fn unpack_param_patterns(&mut self) -> R<()> {
        let pats = std::mem::take(&mut self.pending_patterns);
        for (pat, arg, ty, r) in pats {
            let src = Val { v: arg, ty, repr: r };
            self.destructure(pat, &src)?;
        }
        Ok(())
    }

    fn bind_this(&mut self, class: &str) -> String {
        let ty = Ty::Class(class.to_string());
        let slot = self.alloca("this", "ptr");
        self.emit(format!("store ptr %arg.this, ptr {slot}"));
        self.this_slot = Some(Slot { ptr: slot, ty, repr: Repr::F64, boxed: false });
        "ptr %arg.this".to_string()
    }

    fn gen_fn_decl(&mut self, f: &'a Function<'a>) -> R<()> {
        let name = f.id.as_ref().unwrap().name.as_str().to_string();
        let sig = self.a.fns[&name].clone();
        let body = f.body.as_ref().unwrap();
        if sig.is_async {
            return self.gen_async_fn(&name, &sig, &f.params, body, f.span);
        }
        self.gen_callable(&sig.ll_name, &f.params, &sig, None, body, f.span)
    }

    /// An async function compiles to two LLVM functions: a spawner that packs
    /// the arguments into a heap frame and starts a coroutine, and the body
    /// itself, which runs on that coroutine's own stack. Because the body has a
    /// real stack, `await` inside loops and `try` blocks needs no rewriting.
    fn gen_async_fn(
        &mut self,
        name: &str,
        sig: &FnSig,
        params: &'a FormalParameters<'a>,
        body: &'a FunctionBody<'a>,
        span: Span,
    ) -> R<()> {
        let frame = format!("%AFrame.{}", sanitize(name));
        let ftys: Vec<String> = sig
            .params
            .iter()
            .zip(&sig.param_repr)
            .map(|(t, r)| t.ll_repr(*r).to_string())
            .collect();
        self.env_defs
            .push(format!("{frame} = type {{ {} }}
", if ftys.is_empty() { "i8".into() } else { ftys.join(", ") }));
        let fsize = 8 * ftys.len().max(1) as u64;

        // --- the coroutine body
        let saved_out = std::mem::take(&mut self.out);
        let st = self.save_fn();
        self.cur_ret = (sig.ret.clone(), sig.ret_repr);
        self.in_async = true;
        for (i, (p, ty)) in params.items.iter().zip(&sig.params).enumerate() {
            let r = sig.param_repr[i];
            let gp = self.t();
            self.emit(format!(
                "{gp} = getelementptr inbounds {frame}, ptr %frame, i32 0, i32 {i}"
            ));
            let v = self.load(&gp, ty.ll_repr(r));
            match &p.pattern {
                BindingPattern::BindingIdentifier(id) => {
                    if let Some(sym) = id.symbol_id.get() {
                        let slot = self.declare_local(sym, id.name.as_str(), ty.clone(), r);
                        self.slot_store(&slot, &v, "");
                    }
                }
                pat => {
                    let src = Val { v, ty: ty.clone(), repr: r };
                    self.destructure(pat, &src)?;
                }
            }
        }
        for s in &body.statements {
            self.stmt(s)?;
        }
        if !self.terminated {
            self.emit("call void @ts_task_resolve(i64 0)");
            self.term("ret void");
        }
        let header = format!("define internal void @ts.{}.body(ptr %frame)", sanitize(name));
        self.close_fn(header, saved_out);
        let generated = std::mem::take(&mut self.out);
        self.restore_fn(st);
        self.in_async = false;
        self.aux.push_str(&generated);
        let _ = span;

        // --- the spawner
        let mut decls = Vec::new();
        let mut b = String::new();
        let _ = writeln!(b, "entry:");
        let _ = writeln!(b, "  %fr = call ptr @ts_alloc(i64 {fsize})");
        for (i, (ty, r)) in sig.params.iter().zip(&sig.param_repr).enumerate() {
            let ll = ty.ll_repr(*r);
            decls.push(format!("{ll} %a{i}"));
            let _ = writeln!(
                b,
                "  %p{i} = getelementptr inbounds {frame}, ptr %fr, i32 0, i32 {i}
                   store {ll} %a{i}, ptr %p{i}"
            );
        }
        let _ = writeln!(
            b,
            "  %pr = call ptr @ts_spawn(ptr @ts.{}.body, ptr %fr)
  ret ptr %pr
}}
",
            sanitize(name)
        );
        let _ = write!(
            self.out,
            "define ptr {}({}) #0 {{
{b}
",
            sig.ll_name,
            decls.join(", ")
        );
        Ok(())
    }

    fn gen_callable(
        &mut self,
        ll_name: &str,
        params: &'a FormalParameters<'a>,
        sig: &FnSig,
        receiver: Option<&str>,
        body: &'a FunctionBody<'a>,
        span: Span,
    ) -> R<()> {
        self.cur_ret = (sig.ret.clone(), sig.ret_repr);
        self.cur_class = receiver.map(str::to_string);
        let saved = std::mem::take(&mut self.out);
        self.open_fn();
        let mut decls = Vec::new();
        if let Some(c) = receiver {
            decls.push(self.bind_this(c));
        }
        decls.extend(self.bind_params_defaulted(params, &sig.params, &sig.param_repr, sig.min_args)?);
        self.unpack_param_patterns()?;
        for stmt in &body.statements {
            self.stmt(stmt)?;
        }
        if !self.terminated {
            if sig.ret == Ty::Void {
                self.term("ret void");
            } else {
                self.out = saved;
                return err(span, "not all code paths return a value");
            }
        }
        let ret_ll = sig.ret.ll_repr(sig.ret_repr);
        let header = format!("define {ret_ll} {ll_name}({})", decls.join(", "));
        self.close_fn(header, saved);
        self.cur_class = None;
        self.this_slot = None;
        Ok(())
    }

    fn gen_class(&mut self, class: &'a Class<'a>) -> R<()> {
        let name = class.id.as_ref().unwrap().name.as_str().to_string();
        let mut has_ctor = false;
        for el in &class.body.body {
            let ClassElement::MethodDefinition(m) = el else { continue };
            let f = &m.value;
            let body = f.body.as_ref().unwrap();
            match m.kind {
                MethodDefinitionKind::Constructor => {
                    has_ctor = true;
                    self.gen_ctor(&name, class, &f.params, body)?;
                }
                MethodDefinitionKind::Method => {
                    let mname = prop_name(&m.key).unwrap();
                    let sig = self.a.classes[&name].methods[&mname].clone();
                    // An inherited method is emitted by the class that declared
                    // it; only the declaring class emits a body.
                    if sig.ll_name == format!("@ts.{name}.{mname}") {
                        self.gen_callable(&sig.ll_name, &f.params, &sig, Some(&name), body, m.span)?;
                    }
                }
                MethodDefinitionKind::Get | MethodDefinitionKind::Set => {
                    let pname = prop_name(&m.key).unwrap();
                    let is_get = m.kind == MethodDefinitionKind::Get;
                    let table = if is_get {
                        self.a.classes[&name].getters.get(&pname).cloned()
                    } else {
                        self.a.classes[&name].setters.get(&pname).cloned()
                    };
                    let Some(sig) = table else { continue };
                    if sig.ll_name
                        == format!("@ts.{name}.{}{pname}", if is_get { "get$" } else { "set$" })
                    {
                        self.gen_callable(
                            &sig.ll_name,
                            &f.params,
                            &sig,
                            Some(&name),
                            body,
                            m.span,
                        )?;
                    }
                }
            }
        }
        if !has_ctor {
            self.gen_default_ctor(&name, class)?;
        }
        Ok(())
    }

    fn emit_field_inits(&mut self, class: &'a Class<'a>, cname: &str) -> R<()> {
        let this = self.this_slot.clone().unwrap();
        let obj = self.load(&this.ptr, "ptr");
        for el in &class.body.body {
            let ClassElement::PropertyDefinition(p) = el else { continue };
            let Some(value) = &p.value else { continue };
            let fname = prop_name(&p.key).unwrap();
            let (idx, f) = self.a.classes[cname].field(&fname).unwrap();
            let (fty, frepr) = (f.ty.clone(), f.repr);
            let v = self.expr_as_ty(value, &fty, frepr)?;
            let p2 = self.t();
            let fi = self.field_index(cname, idx);
            self.emit(format!(
                "{p2} = getelementptr inbounds %C.{cname}, ptr {obj}, i32 0, i32 {fi}"
            ));
            let tag = self.tbaa_tag(&format!("ts.field.{cname}.{fname}"));
            self.emit(format!("store {} {}, ptr {p2}{tag}", fty.ll_repr(frepr), v.v));
        }
        Ok(())
    }

    fn gen_ctor(
        &mut self,
        cname: &str,
        class: &'a Class<'a>,
        params: &'a FormalParameters<'a>,
        body: &'a FunctionBody<'a>,
    ) -> R<()> {
        let info = self.a.classes[cname].clone();
        self.cur_ret = (Ty::Void, Repr::F64);
        self.cur_class = Some(cname.to_string());
        let saved = std::mem::take(&mut self.out);
        self.open_fn();
        let mut decls = vec![self.bind_this(cname)];
        let ctor_min = info.ctor_min;
        decls.extend(self.bind_params_defaulted(
            params,
            info.ctor.as_deref().unwrap_or(&[]),
            &info.ctor_repr,
            ctor_min,
        )?);
        self.unpack_param_patterns()?;
        self.emit_field_inits(class, cname)?;
        for stmt in &body.statements {
            self.stmt(stmt)?;
        }
        self.term("ret void");
        let header = format!("define void @ts.{cname}.ctor({})", decls.join(", "));
        self.close_fn(header, saved);
        self.cur_class = None;
        self.this_slot = None;
        Ok(())
    }

    fn gen_default_ctor(&mut self, cname: &str, class: &'a Class<'a>) -> R<()> {
        self.cur_ret = (Ty::Void, Repr::F64);
        self.cur_class = Some(cname.to_string());
        let saved = std::mem::take(&mut self.out);
        self.open_fn();
        let this = self.bind_this(cname);
        self.emit_field_inits(class, cname)?;
        self.term("ret void");
        let header = format!("define void @ts.{cname}.ctor({this})");
        self.close_fn(header, saved);
        self.cur_class = None;
        self.this_slot = None;
        Ok(())
    }

    fn gen_main(&mut self, body: &'a [Statement<'a>]) -> R<()> {
        self.cur_ret = (Ty::Void, Repr::F64);
        let saved = std::mem::take(&mut self.out);
        self.open_fn();
        self.emit("call void @ts_init_argv(i32 %argc, ptr %argvp)");
        for stmt in body {
            match stmt {
                Statement::FunctionDeclaration(_) | Statement::ClassDeclaration(_) => {}
                Statement::VariableDeclaration(decl) => {
                    // Captured bindings already have a global slot; the rest
                    // are ordinary `main` locals.
                    let captured = decl.declarations.iter().any(|d| {
                        matches!(&d.id, BindingPattern::BindingIdentifier(id)
                            if id.symbol_id.get().is_some_and(|s| self.a.captured.contains(&s)))
                    });
                    if !captured {
                        self.var_decl(decl)?;
                        continue;
                    }
                    for d in &decl.declarations {
                        let BindingPattern::BindingIdentifier(id) = &d.id else { continue };
                        let Some(init) = &d.init else { continue };
                        let Some(sym) = id.symbol_id.get() else { continue };
                        let slot = self.globals[&sym].clone();
                        let v = self.expr_as_ty(init, &slot.ty.clone(), slot.repr)?;
                        self.emit(format!(
                            "store {} {}, ptr {}",
                            slot.ty.ll_repr(slot.repr),
                            v.v,
                            slot.ptr
                        ));
                    }
                }
                other => self.stmt(other)?,
            }
        }
        self.emit("call void @ts_run_loop()");
        self.term("ret i32 0");
        self.close_fn("define i32 @main(i32 %argc, ptr %argvp)".into(), saved);
        Ok(())
    }
}

// ------------------------------------------------------------- statements

impl<'a> Lower<'a> {
    /// Reads out every name a pattern introduces.
    fn destructure(&mut self, pat: &'a BindingPattern<'a>, src: &Val) -> R<()> {
        match pat {
            BindingPattern::BindingIdentifier(id) => {
                let Some(sym) = id.symbol_id.get() else { return Ok(()) };
                let ty = self.a.var_ty[&sym].clone();
                let repr = self.a.var_repr.get(&sym).copied().unwrap_or(Repr::Int);
                let slot = self.declare_local(sym, id.name.as_str(), ty.clone(), repr);
                let v = self.to_ty(src.clone(), &ty, repr);
                self.store(&slot, &v, "");
                Ok(())
            }
            BindingPattern::AssignmentPattern(ap) => {
                // The default only applies when the source can be `undefined`.
                if !src.ty.is_opt() {
                    return self.destructure(&ap.left, src);
                }
                let target_ty = match &ap.left {
                    BindingPattern::BindingIdentifier(id) => id
                        .symbol_id
                        .get()
                        .map(|s| self.a.var_ty[&s].clone())
                        .unwrap_or(Ty::Num),
                    _ => src.ty.inner().clone(),
                };
                let some = self.label("dflt.some");
                let none = self.label("dflt.none");
                let done = self.label("dflt.done");
                let slot = self.alloca("dflt", target_ty.ll_repr(Repr::F64));
                let c = self.t();
                self.emit(format!("{c} = icmp eq ptr {}, null", src.v));
                self.term(format!("br i1 {c}, label %{none}, label %{some}"));
                self.place(&some);
                let unwrapped = self.to_ty(src.clone(), &target_ty, Repr::F64);
                self.emit(format!(
                    "store {} {}, ptr {slot}",
                    target_ty.ll_repr(Repr::F64),
                    unwrapped.v
                ));
                self.term(format!("br label %{done}"));
                self.place(&none);
                let dv = self.expr_as_ty(&ap.right, &target_ty, Repr::F64)?;
                self.emit(format!(
                    "store {} {}, ptr {slot}",
                    target_ty.ll_repr(Repr::F64),
                    dv.v
                ));
                self.term(format!("br label %{done}"));
                self.place(&done);
                let v = self.load(&slot, target_ty.ll_repr(Repr::F64));
                let val = Val { v, ty: target_ty, repr: Repr::F64 };
                self.destructure(&ap.left, &val)
            }
            BindingPattern::ObjectPattern(op) => {
                for prop in &op.properties {
                    let Some(name) = prop_name(&prop.key) else { continue };
                    let want = Ty::Void;
                    let fv = self.gen_member_on(src, &name, &want, prop.span)?;
                    self.destructure(&prop.value, &fv)?;
                }
                Ok(())
            }
            BindingPattern::ArrayPattern(ap) => {
                if let Ty::Tuple(elems) = src.ty.inner().clone() {
                    let si = self.tuple_layout(&elems, ap.span)?;
                    let sh = self.a.shapes[si as usize].clone();
                    for (i, el) in ap.elements.iter().enumerate() {
                        let Some(el) = el else { continue };
                        let Some(f) = sh.fields.get(i) else { continue };
                        let p = self.t();
                        self.emit(format!(
                            "{p} = getelementptr inbounds %S.{si}, ptr {}, i32 0, i32 {i}",
                            src.v
                        ));
                        let v = self.load(&p, f.ty.ll_repr(f.repr));
                        let val = Val { v, ty: f.ty.clone(), repr: f.repr };
                        self.destructure(el, &val)?;
                    }
                    return Ok(());
                }
                let Ty::Array(elem) = src.ty.inner().clone() else {
                    return err(ap.span, "expected an array to destructure");
                };
                for (i, el) in ap.elements.iter().enumerate() {
                    let Some(el) = el else { continue };
                    let v = self.array_at_opt(src, i as i64, &elem)?;
                    self.destructure(el, &v)?;
                }
                Ok(())
            }
        }
    }

    /// `src[i]` as `T | undefined`, for destructuring a possibly-short array.
    fn array_at_opt(&mut self, src: &Val, i: i64, elem: &Ty) -> R<Val> {
        let er = elem_repr_of(elem);
        let ll = elem.ll_repr(er);
        let len = self.array_len(&src.v.clone());
        let inb = self.t();
        self.emit(format!("{inb} = icmp ult i64 {i}, {len}"));
        let some = self.label("de.some");
        let none = self.label("de.none");
        let done = self.label("de.done");
        self.term(format!("br i1 {inb}, label %{some}, label %{none}"));
        self.place(&some);
        let d = self.array_data(&src.v.clone());
        let p = self.t();
        self.emit(format!("{p} = getelementptr inbounds {ll}, ptr {d}, i64 {i}"));
        let raw = self.t();
        self.emit(format!("{raw} = load {ll}, ptr {p}"));
        let boxed = if elem.is_ptr() {
            raw
        } else {
            let b = self.t();
            self.emit(format!("{b} = call ptr @ts_alloc(i64 8)"));
            self.emit(format!("store {ll} {raw}, ptr {b}"));
            b
        };
        let sb = self.blk.clone();
        self.term(format!("br label %{done}"));
        self.place(&none);
        let nb = self.blk.clone();
        self.term(format!("br label %{done}"));
        self.place(&done);
        let phi = self.t();
        self.emit(format!("{phi} = phi ptr [ {boxed}, %{sb} ], [ null, %{nb} ]"));
        Ok(Val { v: phi, ty: elem.clone().opt(), repr: Repr::F64 })
    }

    fn var_decl(&mut self, decl: &'a VariableDeclaration<'a>) -> R<()> {
        for d in &decl.declarations {
            if !matches!(d.id, BindingPattern::BindingIdentifier(_)) {
                let Some(init) = &d.init else { continue };
                let src = self.expr(init)?;
                self.destructure(&d.id, &src)?;
                continue;
            }
            let BindingPattern::BindingIdentifier(id) = &d.id else { continue };
            let Some(sym) = id.symbol_id.get() else { continue };
            let ty = self.a.var_ty[&sym].clone();
            let repr = self.a.var_repr.get(&sym).copied().unwrap_or(Repr::Int);
            let slot = self.declare_local(sym, id.name.as_str(), ty, repr);
            if let Some(init) = &d.init {
                let v = self.expr_as_ty(init, &slot.ty.clone(), slot.repr)?;
                self.store(&slot, &v, "");
            }
        }
        Ok(())
    }

    fn stmt(&mut self, stmt: &'a Statement<'a>) -> R<()> {
        match stmt {
            Statement::VariableDeclaration(decl) => self.var_decl(decl),
            Statement::ExpressionStatement(e) => {
                self.expr(&e.expression)?;
                Ok(())
            }
            Statement::ReturnStatement(r) => {
                let (ty, repr) = self.cur_ret.clone();
                match &r.argument {
                    None => {
                        self.run_finallys(0)?;
                        self.pop_handlers(self.try_depth);
                        if self.in_async {
                            self.emit("call void @ts_task_resolve(i64 0)");
                        }
                        self.term("ret void")
                    }
                    Some(e) => {
                        let v = self.expr_as_ty(e, &ty, repr)?;
                        self.run_finallys(0)?;
                        self.pop_handlers(self.try_depth);
                        if self.in_async {
                            let bits = self.to_bits(&v);
                            self.emit(format!("call void @ts_task_resolve(i64 {bits})"));
                            self.term("ret void");
                        } else {
                            self.term(format!("ret {} {}", ty.ll_repr(repr), v.v));
                        }
                    }
                }
                Ok(())
            }
            Statement::BlockStatement(b) => {
                for s in &b.body {
                    self.stmt(s)?;
                }
                Ok(())
            }
            Statement::IfStatement(s) => self.gen_if(s),
            Statement::WhileStatement(s) => self.gen_while(s),
            Statement::DoWhileStatement(s) => self.gen_do_while(s),
            Statement::ForStatement(s) => self.gen_for(s),
            Statement::ForOfStatement(s) => self.gen_for_of(s),
            Statement::BreakStatement(s) => {
                let target = match &s.label {
                    Some(l) => self.labels.get(l.name.as_str()).cloned(),
                    None => self.loops.last().cloned(),
                };
                let Some((_, brk, depth, fdepth)) = target else {
                    return err(s.span, "`break` has no matching loop or label");
                };
                self.run_finallys(fdepth)?;
                self.pop_handlers(self.try_depth - depth);
                self.break_used = true;
                self.term(format!("br label %{brk}"));
                Ok(())
            }
            Statement::ContinueStatement(s) => {
                let target = match &s.label {
                    Some(l) => self.labels.get(l.name.as_str()).cloned(),
                    None => self.loops.last().cloned(),
                };
                let Some((cont, _, depth, fdepth)) = target else {
                    return err(s.span, "`continue` has no matching loop or label");
                };
                self.run_finallys(fdepth)?;
                self.pop_handlers(self.try_depth - depth);
                self.term(format!("br label %{cont}"));
                Ok(())
            }
            Statement::ThrowStatement(t) => {
                let v = self.expr(&t.argument)?;
                self.emit(format!("call void @ts_throw(ptr {})", v.v));
                self.term("unreachable");
                Ok(())
            }
            Statement::TryStatement(t) => self.gen_try(t),
            Statement::SwitchStatement(s) => self.gen_switch(s),
            Statement::LabeledStatement(l) => {
                self.pending_label = Some(l.label.name.as_str().to_string());
                let r = self.stmt(&l.body);
                self.pending_label = None;
                self.labels.remove(l.label.name.as_str());
                r
            }
            _ => Ok(()),
        }
    }

    fn truthy(&mut self, e: &'a Expression<'a>) -> R<String> {
        let v = self.expr(e)?;
        let span = e.span();
        self.truthy_val(&v, span)
    }

    fn truthy_val(&mut self, v: &Val, span: Span) -> R<String> {
        let v = v.clone();
        Ok(match (&v.ty, v.repr) {
            (Ty::Bool, _) => v.v,
            (Ty::Num, Repr::Int) => {
                let r = self.t();
                self.emit(format!("{r} = icmp ne i64 {}, 0", v.v));
                r
            }
            (Ty::Num, Repr::F64) => {
                let r = self.t();
                self.emit(format!("{r} = fcmp one double {}, 0.0", v.v));
                r
            }
            (Ty::Str, _) => {
                let l = self.call_rt("ts_str_u16_len", &[format!("ptr {}", v.v)], "i64");
                let r = self.t();
                self.emit(format!("{r} = icmp ne i64 {l}, 0"));
                r
            }
            (t, _) if t.is_opt() || t.is_ptr() => {
                let a = self.t();
                self.emit(format!("{a} = icmp eq ptr {}, null", v.v));
                let b = self.t();
                self.emit(format!("{b} = icmp eq ptr {}, @ts.null", v.v));
                let n = self.t();
                self.emit(format!("{n} = or i1 {a}, {b}"));
                let r = self.t();
                self.emit(format!("{r} = xor i1 {n}, true"));
                r
            }
            (t, _) => return err(span, format!("`{t}` is not usable as a condition")),
        })
    }

    fn gen_if(&mut self, s: &'a IfStatement<'a>) -> R<()> {
        let cond = self.truthy(&s.test)?;
        let then_l = self.label("if.then");
        let else_l = self.label("if.else");
        let end_l = self.label("if.end");
        let target = if s.alternate.is_some() { else_l.clone() } else { end_l.clone() };
        self.term(format!("br i1 {cond}, label %{then_l}, label %{target}"));
        self.place(&then_l);
        self.stmt(&s.consequent)?;
        let then_open = !self.terminated;
        self.term(format!("br label %{end_l}"));
        let mut else_open = true;
        if let Some(alt) = &s.alternate {
            self.place(&else_l);
            self.stmt(alt)?;
            else_open = !self.terminated;
            self.term(format!("br label %{end_l}"));
        }
        if then_open || else_open {
            self.place(&end_l);
        } else {
            self.terminated = true;
        }
        Ok(())
    }

    fn gen_while(&mut self, s: &'a WhileStatement<'a>) -> R<()> {
        let head = self.label("while.head");
        let body = self.label("while.body");
        let end = self.label("while.end");
        self.term(format!("br label %{head}"));
        self.place(&head);
        let cond = self.truthy(&s.test)?;
        self.term(format!("br i1 {cond}, label %{body}, label %{end}"));
        self.place(&body);
        self.loops.push((head.clone(), end.clone(), self.try_depth, self.finallys.len()));
        if let Some(l) = self.pending_label.take() {
            self.labels.insert(l, (head.clone(), end.clone(), self.try_depth, self.finallys.len()));
        }
        self.stmt(&s.body)?;
        self.loops.pop();
        self.term(format!("br label %{head}"));
        self.place(&end);
        Ok(())
    }

    fn gen_do_while(&mut self, s: &'a DoWhileStatement<'a>) -> R<()> {
        let body = self.label("do.body");
        let test = self.label("do.test");
        let end = self.label("do.end");
        self.term(format!("br label %{body}"));
        self.place(&body);
        self.loops.push((test.clone(), end.clone(), self.try_depth, self.finallys.len()));
        if let Some(l) = self.pending_label.take() {
            self.labels.insert(l, (test.clone(), end.clone(), self.try_depth, self.finallys.len()));
        }
        self.stmt(&s.body)?;
        self.loops.pop();
        self.term(format!("br label %{test}"));
        self.place(&test);
        let cond = self.truthy(&s.test)?;
        self.term(format!("br i1 {cond}, label %{body}, label %{end}"));
        self.place(&end);
        Ok(())
    }

    fn gen_for(&mut self, s: &'a ForStatement<'a>) -> R<()> {
        // `let` bindings in a `for` head get a fresh binding per iteration, so
        // a closure made in one iteration keeps that iteration's value. The
        // copy happens after the body and before the update, which is what
        // CreatePerIterationEnvironment specifies.
        let mut per_iteration: Vec<SymbolId> = Vec::new();
        match &s.init {
            Some(ForStatementInit::VariableDeclaration(d)) => {
                self.var_decl(d)?;
                if d.kind != VariableDeclarationKind::Var {
                    for x in &d.declarations {
                        if let BindingPattern::BindingIdentifier(id) = &x.id {
                            if let Some(sym) = id.symbol_id.get() {
                                if self.a.boxed.contains(&sym) {
                                    per_iteration.push(sym);
                                }
                            }
                        }
                    }
                }
            }
            Some(other) => {
                if let Some(e) = other.as_expression() {
                    self.expr(e)?;
                }
            }
            None => {}
        }
        let head = self.label("for.head");
        let body = self.label("for.body");
        let step = self.label("for.step");
        let end = self.label("for.end");
        self.term(format!("br label %{head}"));
        self.place(&head);
        match &s.test {
            Some(t) => {
                let cond = self.truthy(t)?;
                self.term(format!("br i1 {cond}, label %{body}, label %{end}"));
            }
            None => self.term(format!("br label %{body}")),
        }
        self.place(&body);
        self.loops.push((step.clone(), end.clone(), self.try_depth, self.finallys.len()));
        if let Some(l) = self.pending_label.take() {
            self.labels.insert(l, (step.clone(), end.clone(), self.try_depth, self.finallys.len()));
        }
        self.stmt(&s.body)?;
        self.loops.pop();
        self.term(format!("br label %{step}"));
        self.place(&step);
        for sym in &per_iteration {
            let slot = self.vars[sym].clone();
            let cur = self.slot_load(&slot);
            let cell = self.t();
            self.emit(format!("{cell} = call ptr @ts_alloc(i64 8)"));
            self.emit(format!("store {} {cur}, ptr {cell}", slot.ty.ll_repr(slot.repr)));
            self.emit(format!("store ptr {cell}, ptr {}", slot.ptr));
        }
        if let Some(u) = &s.update {
            self.expr(u)?;
        }
        self.term(format!("br label %{head}"));
        self.place(&end);
        Ok(())
    }

    fn gen_for_of(&mut self, s: &'a ForOfStatement<'a>) -> R<()> {
        let ForStatementLeft::VariableDeclaration(decl) = &s.left else {
            return err(s.span, "`for...of` needs a `const`/`let` binding");
        };
        let pattern = &decl.declarations[0].id;
        let sym = match pattern {
            BindingPattern::BindingIdentifier(id) => id.symbol_id.get(),
            _ => None,
        };
        let subject = self.expr(&s.right)?;
        let (arr, elem) = match subject.ty.inner().clone() {
            Ty::Array(e) => (subject.clone(), e),
            Ty::Iter(e) => {
                // Consuming an iterator materialises what is left of it.
                let a = self.call_rt("ts_iter_rest", &[format!("ptr {}", subject.v)], "ptr");
                (Val { v: a, ty: Ty::Array(e.clone()), repr: Repr::F64 }, e)
            }
            Ty::Set(e) => {
                let a = self.call_rt("ts_map_keys", &[format!("ptr {}", subject.v)], "ptr");
                (Val { v: a, ty: Ty::Array(e.clone()), repr: Repr::F64 }, e)
            }
            Ty::Map(k, v) => {
                let arr = self.gen_map_entries(&subject, &k, &v, s.span)?;
                let elem = Box::new(Ty::Tuple(vec![*k, *v]));
                (arr, elem)
            }
            Ty::Str => {
                let a = self.call_rt("ts_str_chars", &[format!("ptr {}", subject.v)], "ptr");
                (Val { v: a, ty: Ty::Array(Box::new(Ty::Str)), repr: Repr::F64 }, Box::new(Ty::Str))
            }
            other => {
                return err(s.right.span(), format!("`for...of` cannot iterate a `{other}`"))
            }
        };
        let er = elem_repr_of(&elem);
        let ell = elem.ll_repr(er);

        let arr_slot = self.alloca("iter", "ptr");
        self.emit(format!("store ptr {}, ptr {arr_slot}", arr.v));
        let i_slot = self.alloca("i", "i64");
        self.emit(format!("store i64 0, ptr {i_slot}"));
        let v_slot = self.alloca("item", ell);
        if let Some(sm) = sym {
            self.vars.insert(
                sm,
                Slot { ptr: v_slot.clone(), ty: (*elem).clone(), repr: er, boxed: false },
            );
        }

        let head = self.label("forof.head");
        let body = self.label("forof.body");
        let step = self.label("forof.step");
        let end = self.label("forof.end");
        self.term(format!("br label %{head}"));
        self.place(&head);
        let a = self.load(&arr_slot, "ptr");
        let i = self.load(&i_slot, "i64");
        let len = self.array_len(&a);
        let cmp = self.t();
        self.emit(format!("{cmp} = icmp ult i64 {i}, {len}"));
        self.term(format!("br i1 {cmp}, label %{body}, label %{end}"));
        self.place(&body);
        let d = self.array_data(&a);
        let p = self.t();
        self.emit(format!("{p} = getelementptr inbounds {ell}, ptr {d}, i64 {i}"));
        let tag = self.elem_tbaa(&elem, er);
        let v = self.t();
        self.emit(format!("{v} = load {ell}, ptr {p}{tag}"));
        self.emit(format!("store {ell} {v}, ptr {v_slot}"));
        if sym.is_none() {
            // `for (const [k, v] of ...)`: unpack into fresh bindings each pass.
            let src = Val { v: v.clone(), ty: (*elem).clone(), repr: er };
            self.destructure(pattern, &src)?;
        }
        self.loops.push((step.clone(), end.clone(), self.try_depth, self.finallys.len()));
        if let Some(l) = self.pending_label.take() {
            self.labels.insert(l, (step.clone(), end.clone(), self.try_depth, self.finallys.len()));
        }
        self.stmt(&s.body)?;
        self.loops.pop();
        self.term(format!("br label %{step}"));
        self.place(&step);
        let i2 = self.load(&i_slot, "i64");
        let inc = self.t();
        self.emit(format!("{inc} = add nuw nsw i64 {i2}, 1"));
        self.emit(format!("store i64 {inc}, ptr {i_slot}"));
        self.term(format!("br label %{head}"));
        self.place(&end);
        Ok(())
    }
}

// ------------------------------------------------------------ expressions

impl<'a> Lower<'a> {
    fn expr(&mut self, e: &'a Expression<'a>) -> R<Val> {
        let v = self.expr_raw(e)?;
        let want = self.ty_of(e);
        // Narrowing recorded `T` where the storage still holds `T | null`.
        if v.ty.is_opt() && !want.is_opt() && want != Ty::Void {
            let r = self.repr_of(e);
            return Ok(self.to_ty(v, &want, r));
        }
        Ok(v)
    }

    fn expr_raw(&mut self, e: &'a Expression<'a>) -> R<Val> {
        let ty = self.ty_of(e);
        match e {
            Expression::NumericLiteral(n) => Ok(match self.repr_of(e) {
                Repr::Int => Val { v: format!("{}", n.value as i64), ty, repr: Repr::Int },
                Repr::F64 => Val { v: fpconst(n.value), ty, repr: Repr::F64 },
            }),
            Expression::NullLiteral(_) => {
                Ok(Val { v: "@ts.null".into(), ty: Ty::Null, repr: Repr::F64 })
            }
            Expression::ObjectExpression(o) => {
                let Ty::Shape(si) = ty.inner().clone() else {
                    return err(o.span, "object literal without an object type");
                };
                let sh = self.a.shapes[si as usize].clone();
                let obj = self.t();
                self.emit(format!("{obj} = call ptr @ts_alloc(i64 {})", sh.size));
                for prop in &o.properties {
                    let ObjectPropertyKind::ObjectProperty(pr) = prop else { continue };
                    let Some(name) = prop_name(&pr.key) else { continue };
                    let Some((idx, f)) = sh.field(&name) else { continue };
                    let (fty, frepr) = (f.ty.clone(), f.repr);
                    let v = self.expr_as_ty(&pr.value, &fty, frepr)?;
                    let p = self.t();
                    self.emit(format!(
                        "{p} = getelementptr inbounds %S.{si}, ptr {obj}, i32 0, i32 {idx}"
                    ));
                    let tag = self.tbaa_tag(&format!("ts.prop.{si}.{name}"));
                    self.emit(format!("store {} {}, ptr {p}{tag}", fty.ll_repr(frepr), v.v));
                }
                Ok(Val { v: obj, ty, repr: Repr::F64 })
            }
            Expression::BooleanLiteral(b) => Ok(Val {
                v: if b.value { "true" } else { "false" }.into(),
                ty,
                repr: Repr::F64,
            }),
            Expression::StringLiteral(s) => {
                let g = self.intern(s.value.as_str());
                Ok(Val { v: g, ty, repr: Repr::F64 })
            }
            Expression::TemplateLiteral(t) => self.gen_template(t),
            Expression::ParenthesizedExpression(p) => self.expr(&p.expression),
            Expression::TSNonNullExpression(p) => {
                let v = self.expr(&p.expression)?;
                let want = ty.clone();
                let wr = self.repr_of(e);
                Ok(self.to_ty(v, &want, wr))
            }
            Expression::TSAsExpression(a) => {
                let want = self.repr_of(e);
                self.as_repr(&a.expression, want)
            }
            Expression::Identifier(id) => {
                let Some(sym) = self.sym_of(id) else {
                    return match id.name.as_str() {
                        "undefined" => {
                            Ok(Val { v: "null".into(), ty: Ty::Undef, repr: Repr::F64 })
                        }
                        "NaN" => Ok(Val {
                            v: fpconst(f64::NAN),
                            ty: Ty::Num,
                            repr: Repr::F64,
                        }),
                        "Infinity" => Ok(Val {
                            v: fpconst(f64::INFINITY),
                            ty: Ty::Num,
                            repr: Repr::F64,
                        }),
                        _ => err(id.span, format!("`{}` is not defined", id.name)),
                    };
                };
                let Some(slot) = self.lookup(sym) else {
                    // A bare reference to a top-level function is a value.
                    if self.a.fns.contains_key(id.name.as_str()) {
                        return self.closure_of_fn(&id.name.as_str().to_string());
                    }
                    return err(id.span, format!("`{}` is used before it is defined", id.name));
                };
                let v = self.slot_load(&slot);
                Ok(Val { v, ty: slot.ty, repr: slot.repr })
            }
            Expression::ThisExpression(t) => {
                let Some(slot) = self.this_slot.clone() else {
                    return err(t.span, "`this` outside a method");
                };
                let v = self.load(&slot.ptr, "ptr");
                Ok(Val { v, ty: slot.ty, repr: Repr::F64 })
            }
            Expression::UnaryExpression(u) => self.gen_unary(u, e),
            Expression::BinaryExpression(b) => self.gen_binary(b, e),
            Expression::LogicalExpression(l) => self.gen_logical(l, e),
            Expression::ConditionalExpression(c) => self.gen_ternary(c, e),
            Expression::AssignmentExpression(a) => self.gen_assign(a),
            Expression::UpdateExpression(u) => self.gen_update(u),
            Expression::CallExpression(c) => self.gen_call(c),
            Expression::NewExpression(n) => self.gen_new(n),
            Expression::StaticMemberExpression(m) => self.gen_static_member(m),
            Expression::ComputedMemberExpression(m) => {
                let obj_ty = self.a.ty.get(&m.object.node_id()).cloned().unwrap_or(Ty::Num);
                if let Ty::Tuple(elems) = obj_ty.inner() {
                    let elems = elems.clone();
                    let Expression::NumericLiteral(n) = &m.expression else {
                        return err(m.span, "a tuple index must be a literal");
                    };
                    let i = n.value as usize;
                    let obj = self.expr(&m.object)?;
                    let si = self.tuple_layout(&elems, m.span)?;
                    let sh = self.a.shapes[si as usize].clone();
                    let f = &sh.fields[i];
                    let p = self.t();
                    self.emit(format!(
                        "{p} = getelementptr inbounds %S.{si}, ptr {}, i32 0, i32 {i}",
                        obj.v
                    ));
                    let v = self.load(&p, f.ty.ll_repr(f.repr));
                    return Ok(Val { v, ty: f.ty.clone(), repr: f.repr });
                }
                if ty.is_opt() {
                    return self.gen_checked_index(m, ty.inner().clone());
                }
                let (p, elem, er) = self.index_slot(m, e.node_id(), false)?;
                let ll = elem.ll_repr(er);
                let tag = self.elem_tbaa(&elem, er);
                let v = self.t();
                self.emit(format!("{v} = load {ll}, ptr {p}{tag}"));
                Ok(Val { v, ty: elem, repr: er })
            }
            Expression::ChainExpression(ch) => self.gen_chain(ch, &ty, e),
            Expression::AwaitExpression(aw) => {
                let p = self.expr(&aw.argument)?;
                if !matches!(p.ty.inner(), Ty::Promise(_)) {
                    return Ok(p); // awaiting a plain value is the identity
                }
                let bits = self.t();
                self.emit(format!("{bits} = call i64 @ts_await(ptr {})", p.v));
                let r = self.repr_of(e);
                let v = self.from_bits(&bits, &ty, r);
                Ok(Val { v, ty, repr: r })
            }
            Expression::ArrayExpression(a) => self.gen_array_lit(a, &ty),
            Expression::ArrowFunctionExpression(f) => {
                let body = match &f.body {
                    ArrowFunctionBody::FunctionBody(b) => LamBodyRef::Block(b),
                    other => LamBodyRef::Expr(other.as_expression().unwrap()),
                };
                self.gen_lambda(e.node_id(), &f.params, body, f.span)
            }
            Expression::FunctionExpression(f) => {
                let b = f.body.as_ref().unwrap();
                self.gen_lambda(e.node_id(), &f.params, LamBodyRef::Block(b), f.span)
            }
            other => err(other.span(), "this expression is outside the supported subset"),
        }
    }

    fn gen_template(&mut self, t: &'a TemplateLiteral<'a>) -> R<Val> {
        let mut acc: Option<String> = None;
        for (i, quasi) in t.quasis.iter().enumerate() {
            let raw = quasi.value.cooked.as_ref().map(|c| c.as_str()).unwrap_or("");
            if !raw.is_empty() || acc.is_none() {
                let g = self.intern(raw);
                acc = Some(match acc {
                    None => g,
                    Some(prev) => self.concat(&prev, &g),
                });
            }
            if let Some(e) = t.expressions.get(i) {
                let v = self.expr_at(e)?;
                let s = self.to_string_val(&v, e.span())?;
                let prev = acc.take().unwrap();
                acc = Some(self.concat(&prev, &s));
            }
        }
        Ok(Val { v: acc.unwrap(), ty: Ty::Str, repr: Repr::F64 })
    }

    fn gen_unary(&mut self, u: &'a UnaryExpression<'a>, whole: &'a Expression<'a>) -> R<Val> {
        match u.operator {
            UnaryOperator::LogicalNot => {
                let c = self.truthy(&u.argument)?;
                let r = self.t();
                self.emit(format!("{r} = xor i1 {c}, true"));
                Ok(Val { v: r, ty: Ty::Bool, repr: Repr::F64 })
            }
            UnaryOperator::UnaryNegation => {
                let want = self.repr_of(whole);
                let v = self.as_repr(&u.argument, want)?;
                let r = self.t();
                match want {
                    Repr::Int => self.emit(format!("{r} = sub nsw i64 0, {}", v.v)),
                    Repr::F64 => {
                        let f = self.ffast();
                        self.emit(format!("{r} = fneg {f}double {}", v.v))
                    }
                }
                Ok(Val { v: r, ty: Ty::Num, repr: want })
            }
            UnaryOperator::UnaryPlus => {
                let want = self.repr_of(whole);
                self.as_repr(&u.argument, want)
            }
            UnaryOperator::BitwiseNot => {
                let v = self.as_repr(&u.argument, Repr::Int)?;
                let tr = self.t();
                self.emit(format!("{tr} = trunc i64 {} to i32", v.v));
                let r = self.t();
                self.emit(format!("{r} = xor i32 {tr}, -1"));
                let x = self.t();
                self.emit(format!("{x} = sext i32 {r} to i64"));
                Ok(Val { v: x, ty: Ty::Num, repr: Repr::Int })
            }
            op => err(u.span, format!("unary `{}` is not supported", op.as_str())),
        }
    }

    fn gen_binary(&mut self, b: &'a BinaryExpression<'a>, whole: &'a Expression<'a>) -> R<Val> {
        use BinaryOperator as B;
        let lty = self.ty_of(&b.left);
        let rty = self.ty_of(&b.right);
        let result = self.ty_of(whole);

        if b.operator == B::Addition && result == Ty::Str {
            let l = self.expr_at(&b.left)?;
            let ls = self.to_string_val(&l, b.left.span())?;
            let r = self.expr_at(&b.right)?;
            let rs = self.to_string_val(&r, b.right.span())?;
            let v = self.concat(&ls, &rs);
            return Ok(Val { v, ty: Ty::Str, repr: Repr::F64 });
        }

        // `x == null` is loose and matches `undefined` too; `x === null` does
        // not. Both are handled before the general reference comparison.
        if matches!(b.operator, B::Equality | B::Inequality) {
            let nullish = |t: &Ty| matches!(t, Ty::Null | Ty::Undef);
            let other = if nullish(&rty) {
                Some(&b.left)
            } else if nullish(&lty) {
                Some(&b.right)
            } else {
                None
            };
            if let Some(target) = other {
                let v = self.expr(target)?;
                let a = self.t();
                self.emit(format!("{a} = icmp eq ptr {}, null", v.v));
                let c = self.t();
                self.emit(format!("{c} = icmp eq ptr {}, @ts.null", v.v));
                let n = self.t();
                self.emit(format!("{n} = or i1 {a}, {c}"));
                let out = if b.operator == B::Equality {
                    n
                } else {
                    let x = self.t();
                    self.emit(format!("{x} = xor i1 {n}, true"));
                    x
                };
                return Ok(Val { v: out, ty: Ty::Bool, repr: Repr::F64 });
            }
        }

        // Equality/comparison over strings, booleans and references.
        if matches!(
            b.operator,
            B::Equality | B::StrictEquality | B::Inequality | B::StrictInequality
        ) && !lty.is_num()
        {
            let l = self.expr(&b.left)?;
            let r = self.expr(&b.right)?;
            let eq = matches!(b.operator, B::Equality | B::StrictEquality);
            let nullish = matches!(lty, Ty::Null | Ty::Undef) || matches!(rty, Ty::Null | Ty::Undef);
            if lty == Ty::Str && !nullish {
                let c = self.t();
                self.emit(format!("{c} = call i32 @ts_str_eq(ptr {}, ptr {})", l.v, r.v));
                let o = self.t();
                self.emit(format!("{o} = icmp {} i32 {c}, 0", if eq { "ne" } else { "eq" }));
                return Ok(Val { v: o, ty: Ty::Bool, repr: Repr::F64 });
            }
            let o = self.t();
            let ll = if nullish || l.ty.is_ptr() || l.ty.is_opt() { "ptr" } else { l.ll() };
            self.emit(format!(
                "{o} = icmp {} {ll} {}, {}",
                if eq { "eq" } else { "ne" },
                l.v,
                r.v
            ));
            return Ok(Val { v: o, ty: Ty::Bool, repr: Repr::F64 });
        }

        // String ordering is by UTF-16 code unit, which `ts_str_cmp` gives.
        if lty == Ty::Str && rty == Ty::Str {
            let l = self.expr(&b.left)?;
            let r = self.expr(&b.right)?;
            let c = self.call_rt(
                "ts_str_cmp",
                &[format!("ptr {}", l.v), format!("ptr {}", r.v)],
                "i32",
            );
            let pred = match b.operator {
                B::LessThan => "slt",
                B::LessEqualThan => "sle",
                B::GreaterThan => "sgt",
                B::GreaterEqualThan => "sge",
                op => return err(b.span, format!("operator `{}` is not supported on strings", op.as_str())),
            };
            let o = self.t();
            self.emit(format!("{o} = icmp {pred} i32 {c}, 0"));
            return Ok(Val { v: o, ty: Ty::Bool, repr: Repr::F64 });
        }

        // Numeric. Comparisons take the join of the operand representations;
        // arithmetic takes the representation the inference pass assigned to
        // the whole expression.
        let is_cmp = matches!(
            b.operator,
            B::LessThan
                | B::LessEqualThan
                | B::GreaterThan
                | B::GreaterEqualThan
                | B::Equality
                | B::StrictEquality
                | B::Inequality
                | B::StrictInequality
        );
        let bitwise = matches!(
            b.operator,
            B::BitwiseAnd | B::BitwiseOR | B::BitwiseXOR | B::ShiftLeft | B::ShiftRight
                | B::ShiftRightZeroFill
        );

        if bitwise {
            let l = self.as_repr(&b.left, Repr::Int)?;
            let r = self.as_repr(&b.right, Repr::Int)?;
            let lt = self.t();
            self.emit(format!("{lt} = trunc i64 {} to i32", l.v));
            let rt = self.t();
            self.emit(format!("{rt} = trunc i64 {} to i32", r.v));
            let op = match b.operator {
                B::BitwiseAnd => "and",
                B::BitwiseOR => "or",
                B::BitwiseXOR => "xor",
                B::ShiftLeft => "shl",
                B::ShiftRight => "ashr",
                _ => "lshr",
            };
            let masked = if matches!(b.operator, B::ShiftLeft | B::ShiftRight | B::ShiftRightZeroFill)
            {
                let m = self.t();
                self.emit(format!("{m} = and i32 {rt}, 31"));
                m
            } else {
                rt
            };
            let res = self.t();
            self.emit(format!("{res} = {op} i32 {lt}, {masked}"));
            let ext = self.t();
            if b.operator == B::ShiftRightZeroFill {
                self.emit(format!("{ext} = zext i32 {res} to i64"));
            } else {
                self.emit(format!("{ext} = sext i32 {res} to i64"));
            }
            return Ok(Val { v: ext, ty: Ty::Num, repr: Repr::Int });
        }

        let opr = if is_cmp {
            self.repr_of(&b.left).join(self.repr_of(&b.right))
        } else {
            self.repr_of(whole)
        };
        let l = self.as_repr(&b.left, opr)?;
        let r = self.as_repr(&b.right, opr)?;

        if b.operator == B::Exponential {
            let lf = self.coerce(l, Repr::F64);
            let rf = self.coerce(r, Repr::F64);
            self.intrinsics.insert("pow");
            let t = self.t();
            self.emit(format!(
                "{t} = call double @llvm.pow.f64(double {}, double {})",
                lf.v, rf.v
            ));
            let out = Val { v: t, ty: Ty::Num, repr: Repr::F64 };
            let want = self.repr_of(whole);
            return Ok(self.coerce(out, want));
        }

        let f = self.ffast();
        let (op, ty) = match (b.operator, opr) {
            (B::Addition, Repr::Int) => ("add nsw".to_string(), Ty::Num),
            (B::Subtraction, Repr::Int) => ("sub nsw".to_string(), Ty::Num),
            (B::Multiplication, Repr::Int) => ("mul nsw".to_string(), Ty::Num),
            (B::Remainder, Repr::Int) => ("srem".to_string(), Ty::Num),
            (B::Addition, _) => (format!("fadd {f}"), Ty::Num),
            (B::Subtraction, _) => (format!("fsub {f}"), Ty::Num),
            (B::Multiplication, _) => (format!("fmul {f}"), Ty::Num),
            (B::Division, _) => (format!("fdiv {f}"), Ty::Num),
            (B::Remainder, _) => (format!("frem {f}"), Ty::Num),
            (B::LessThan, Repr::Int) => ("icmp slt".into(), Ty::Bool),
            (B::LessEqualThan, Repr::Int) => ("icmp sle".into(), Ty::Bool),
            (B::GreaterThan, Repr::Int) => ("icmp sgt".into(), Ty::Bool),
            (B::GreaterEqualThan, Repr::Int) => ("icmp sge".into(), Ty::Bool),
            (B::Equality | B::StrictEquality, Repr::Int) => ("icmp eq".into(), Ty::Bool),
            (B::Inequality | B::StrictInequality, Repr::Int) => ("icmp ne".into(), Ty::Bool),
            (B::LessThan, _) => ("fcmp olt".into(), Ty::Bool),
            (B::LessEqualThan, _) => ("fcmp ole".into(), Ty::Bool),
            (B::GreaterThan, _) => ("fcmp ogt".into(), Ty::Bool),
            (B::GreaterEqualThan, _) => ("fcmp oge".into(), Ty::Bool),
            (B::Equality | B::StrictEquality, _) => ("fcmp oeq".into(), Ty::Bool),
            (B::Inequality | B::StrictInequality, _) => ("fcmp une".into(), Ty::Bool),
            (op, _) => return err(b.span, format!("operator `{}` is not supported", op.as_str())),
        };
        let t = self.t();
        self.emit(format!("{t} = {op} {} {}, {}", l.ll(), l.v, r.v));
        Ok(Val {
            v: t,
            repr: if ty == Ty::Bool { Repr::F64 } else { opr },
            ty,
        })
    }

    /// `a && b` and `a || b` yield one of the operands, so both branches must
    /// produce a value of the result type rather than a boolean.
    fn gen_logical(&mut self, l: &'a LogicalExpression<'a>, whole: &'a Expression<'a>) -> R<Val> {
        let ty = self.ty_of(whole);
        let repr = self.repr_of(whole);
        let rhs_l = self.label("log.rhs");
        let end_l = self.label("log.end");

        let lv = self.expr(&l.left)?;
        if l.operator == LogicalOperator::Coalesce && !lv.ty.is_opt() && !lv.ty.is_ptr() {
            // A `number` or `boolean` is never nullish, so `??` short-circuits
            // to the left operand with no test at all.
            return Ok(self.to_ty(lv, &ty, repr));
        }
        let cond = match l.operator {
            // `??` tests for nullish, `&&`/`||` test for truthiness.
            LogicalOperator::Coalesce => {
                let a = self.t();
                self.emit(format!("{a} = icmp eq ptr {}, null", lv.v));
                let b = self.t();
                self.emit(format!("{b} = icmp eq ptr {}, @ts.null", lv.v));
                let n = self.t();
                self.emit(format!("{n} = or i1 {a}, {b}"));
                let r = self.t();
                self.emit(format!("{r} = xor i1 {n}, true"));
                r
            }
            _ => self.truthy_val(&lv, l.left.span())?,
        };
        // Unwrapping the left operand has to happen on the branch that keeps
        // it: for `x ?? d` with `x` undefined, unwrapping would dereference a
        // null pointer.
        let short_l = self.label("log.short");
        match l.operator {
            LogicalOperator::And => {
                self.term(format!("br i1 {cond}, label %{rhs_l}, label %{short_l}"))
            }
            _ => self.term(format!("br i1 {cond}, label %{short_l}, label %{rhs_l}")),
        }
        self.place(&short_l);
        let short = self.to_ty(lv, &ty, repr);
        let lhs_blk = self.blk.clone();
        self.term(format!("br label %{end_l}"));
        self.place(&rhs_l);
        let rhs = self.expr_as_ty(&l.right, &ty, repr)?;
        let rhs_blk = self.blk.clone();
        self.term(format!("br label %{end_l}"));
        self.place(&end_l);
        let t = self.t();
        self.emit(format!(
            "{t} = phi {} [ {}, %{lhs_blk} ], [ {}, %{rhs_blk} ]",
            ty.ll_repr(repr),
            short.v,
            rhs.v
        ));
        Ok(Val { v: t, ty, repr })
    }

    fn gen_ternary(&mut self, c: &'a ConditionalExpression<'a>, whole: &'a Expression<'a>) -> R<Val> {
        let want = self.repr_of(whole);
        let ty = self.ty_of(whole);
        let then_l = self.label("tern.then");
        let else_l = self.label("tern.else");
        let end_l = self.label("tern.end");
        let cond = self.truthy(&c.test)?;
        self.term(format!("br i1 {cond}, label %{then_l}, label %{else_l}"));
        self.place(&then_l);
        let a = self.as_repr(&c.consequent, want)?;
        let a_blk = self.blk.clone();
        self.term(format!("br label %{end_l}"));
        self.place(&else_l);
        let b = self.as_repr(&c.alternate, want)?;
        let b_blk = self.blk.clone();
        self.term(format!("br label %{end_l}"));
        self.place(&end_l);
        let t = self.t();
        self.emit(format!(
            "{t} = phi {} [ {}, %{a_blk} ], [ {}, %{b_blk} ]",
            a.ll(),
            a.v,
            b.v
        ));
        Ok(Val { v: t, ty, repr: want })
    }

    fn ident_slot(&mut self, id: &IdentifierReference<'_>) -> R<Slot> {
        let Some(sym) = self.sym_of(id) else {
            return err(id.span, format!("`{}` is not defined", id.name));
        };
        let Some(slot) = self.lookup(sym) else {
            return err(id.span, format!("`{}` is used before it is defined", id.name));
        };
        Ok(slot)
    }

    fn field_slot(&mut self, m: &'a StaticMemberExpression<'a>) -> R<Slot> {
        let obj = self.expr(&m.object)?;
        let prop = m.property.name.as_str().to_string();
        if let Ty::Shape(si) = obj.ty.inner().clone() {
            let sh = self.a.shapes[si as usize].clone();
            let Some((idx, f)) = sh.field(&prop) else {
                return err(m.span, format!("object has no property `{prop}`"));
            };
            let (fty, frepr) = (f.ty.clone(), f.repr);
            let p = self.t();
            self.emit(format!(
                "{p} = getelementptr inbounds %S.{si}, ptr {}, i32 0, i32 {idx}",
                obj.v
            ));
            return Ok(Slot { ptr: p, ty: fty, repr: frepr, boxed: false });
        }
        let Ty::Class(cname) = obj.ty.inner().clone() else {
            return err(m.span, format!("`{}` has no field `{}`", obj.ty, m.property.name));
        };
        let Some((idx, f)) = self.a.classes[&cname].field(&prop) else {
            return err(m.span, format!("`{cname}` has no field `{prop}`"));
        };
        let (fty, frepr) = (f.ty.clone(), f.repr);
        let p = self.t();
        let fi = self.field_index(&cname, idx);
        self.emit(format!(
            "{p} = getelementptr inbounds %C.{cname}, ptr {}, i32 0, i32 {fi}",
            obj.v
        ));
        Ok(Slot { ptr: p, ty: fty, repr: frepr, boxed: false })
    }

    fn target_slot(&mut self, t: &'a AssignmentTarget<'a>, node: NodeId) -> R<Slot> {
        match t {
            AssignmentTarget::AssignmentTargetIdentifier(id) => self.ident_slot(id),
            AssignmentTarget::StaticMemberExpression(m) => self.field_slot(m),
            AssignmentTarget::ComputedMemberExpression(m) => {
                let (p, ty, repr) = self.index_slot(m, node, true)?;
                Ok(Slot { ptr: p, ty, repr, boxed: false })
            }
            other => err(other.span(), "unsupported assignment target"),
        }
    }

    fn simple_slot(&mut self, t: &'a SimpleAssignmentTarget<'a>, node: NodeId) -> R<Slot> {
        match t {
            SimpleAssignmentTarget::AssignmentTargetIdentifier(id) => self.ident_slot(id),
            SimpleAssignmentTarget::StaticMemberExpression(m) => self.field_slot(m),
            SimpleAssignmentTarget::ComputedMemberExpression(m) => {
                let (p, ty, repr) = self.index_slot(m, node, true)?;
                Ok(Slot { ptr: p, ty, repr, boxed: false })
            }
            other => err(other.span(), "unsupported assignment target"),
        }
    }

    fn store(&mut self, slot: &Slot, v: &Val, tag: &str) {
        let a = self.slot_addr(slot);
        self.emit(format!("store {} {}, ptr {a}{tag}", slot.ty.ll_repr(slot.repr), v.v));
    }

    fn slot_tag(&mut self, t: &'a AssignmentTarget<'a>, slot: &Slot) -> String {
        match t {
            AssignmentTarget::ComputedMemberExpression(_) => {
                self.elem_tbaa(&slot.ty, slot.repr)
            }
            AssignmentTarget::StaticMemberExpression(m) => {
                if let Ty::Class(_) = &slot.ty {
                    String::new()
                } else {
                    let obj = self.a.ty.get(&m.object.node_id()).cloned();
                    match obj {
                        Some(Ty::Class(c)) => {
                            self.tbaa_tag(&format!("ts.field.{c}.{}", m.property.name))
                        }
                        _ => String::new(),
                    }
                }
            }
            _ => String::new(),
        }
    }

    fn gen_assign(&mut self, a: &'a AssignmentExpression<'a>) -> R<Val> {
        use AssignmentOperator as A;
        // A property backed by an accessor is a call, not a store.
        if let AssignmentTarget::StaticMemberExpression(m) = &a.left {
            let obj_ty = self.a.ty.get(&m.object.node_id()).cloned();
            if let Some(Ty::Class(c)) = obj_ty.as_ref().map(|t| t.inner().clone()) {
                if let Some(st) = self.a.classes[&c].setters.get(m.property.name.as_str()).cloned()
                {
                    if a.operator != A::Assign {
                        return err(a.span, "compound assignment through a setter is not supported");
                    }
                    let obj = self.expr(&m.object)?;
                    let want = st.params.first().cloned().unwrap_or(Ty::Num);
                    let v = self.expr_as_ty(&a.right, &want, st.param_repr[0])?;
                    self.gen_accessor_call(&st, &obj, Some(v.clone()))?;
                    return Ok(v);
                }
            }
        }
        let slot = self.target_slot(&a.left, a.left.node_id())?;
        let tag = self.slot_tag(&a.left, &slot);
        let value = match a.operator {
            A::Assign => self.expr_as_ty(&a.right, &slot.ty.clone(), slot.repr)?,
            _ => {
                let cur = self.slot_load(&slot);
                if slot.ty == Ty::Str {
                    let r = self.expr_at(&a.right)?;
                    let rs = self.to_string_val(&r, a.right.span())?;
                    let v = self.concat(&cur, &rs);
                    Val { v, ty: Ty::Str, repr: Repr::F64 }
                } else {
                    let rhs = self.as_repr(&a.right, slot.repr)?;
                    let f = self.ffast();
                    let op = match (a.operator, slot.repr) {
                        (A::Addition, Repr::Int) => "add nsw".to_string(),
                        (A::Subtraction, Repr::Int) => "sub nsw".to_string(),
                        (A::Multiplication, Repr::Int) => "mul nsw".to_string(),
                        (A::Remainder, Repr::Int) => "srem".to_string(),
                        (A::Addition, _) => format!("fadd {f}"),
                        (A::Subtraction, _) => format!("fsub {f}"),
                        (A::Multiplication, _) => format!("fmul {f}"),
                        (A::Division, _) => format!("fdiv {f}"),
                        (A::Remainder, _) => format!("frem {f}"),
                        (op, _) => {
                            return err(a.span, format!("`{}` is not supported", op.as_str()))
                        }
                    };
                    let t = self.t();
                    let ll = slot.ty.ll_repr(slot.repr);
                    self.emit(format!("{t} = {op} {ll} {cur}, {}", rhs.v));
                    Val { v: t, ty: slot.ty.clone(), repr: slot.repr }
                }
            }
        };
        self.store(&slot, &value, &tag);
        Ok(value)
    }

    fn gen_update(&mut self, u: &'a UpdateExpression<'a>) -> R<Val> {
        let slot = self.simple_slot(&u.argument, u.argument.node_id())?;
        let ll = slot.ty.ll_repr(slot.repr);
        let cur = self.slot_load(&slot);
        let next = self.t();
        match slot.repr {
            Repr::Int => {
                let op = if u.operator == UpdateOperator::Increment { "add" } else { "sub" };
                self.emit(format!("{next} = {op} nsw i64 {cur}, 1"));
            }
            Repr::F64 => {
                let op = if u.operator == UpdateOperator::Increment { "fadd" } else { "fsub" };
                let f = self.ffast();
                self.emit(format!("{next} = {op} {f}double {cur}, 1.0"));
            }
        }
        let addr = self.slot_addr(&slot);
        self.emit(format!("store {ll} {next}, ptr {addr}"));
        Ok(Val {
            v: if u.prefix { next } else { cur },
            ty: Ty::Num,
            repr: slot.repr,
        })
    }

    fn gen_array_lit(&mut self, a: &'a ArrayExpression<'a>, ty: &Ty) -> R<Val> {
        if let Ty::Tuple(elems) = ty.inner() {
            let elems = elems.clone();
            let si = self.tuple_layout(&elems, a.span)?;
            let sh = self.a.shapes[si as usize].clone();
            let obj = self.t();
            self.emit(format!("{obj} = call ptr @ts_alloc(i64 {})", sh.size));
            for (i, el) in a.elements.iter().enumerate() {
                let Some(e) = el.as_expression() else { continue };
                let Some(f) = sh.fields.get(i) else { continue };
                let v = self.expr_as_ty(e, &f.ty.clone(), f.repr)?;
                let p = self.t();
                self.emit(format!(
                    "{p} = getelementptr inbounds %S.{si}, ptr {obj}, i32 0, i32 {i}"
                ));
                self.emit(format!("store {} {}, ptr {p}", f.ty.ll_repr(f.repr), v.v));
            }
            return Ok(Val { v: obj, ty: ty.clone(), repr: Repr::F64 });
        }
        let Ty::Array(elem) = ty else {
            return err(a.span, "array literal without an array type");
        };
        let er = elem_repr_of(elem);
        let ll = elem.ll_repr(er);
        let (size, _) = elem.layout(er);
        let has_spread = a
            .elements
            .iter()
            .any(|e| matches!(e, ArrayExpressionElement::SpreadElement(_)));
        if has_spread {
            // Length is not known until the spreads are evaluated, so build by
            // appending.
            let arr = self.t();
            self.emit(format!("{arr} = call ptr @ts_array_new(i64 {size}, i64 0, ptr null)"));
            let tag = self.elem_tbaa(elem, er);
            for el in &a.elements {
                if let ArrayExpressionElement::SpreadElement(sp) = el {
                    let src = self.expr(&sp.argument)?;
                    let src = self.to_array(&src, sp.span)?;
                    let joined = self.call_rt(
                        "ts_array_concat",
                        &[format!("ptr {arr}"), format!("ptr {}", src.v)],
                        "ptr",
                    );
                    // `concat` returns a new array; copy it back into `arr` by
                    // continuing from the joined result.
                    self.emit(format!(
                        "call void @ts_array_adopt(ptr {arr}, ptr {joined})"
                    ));
                    continue;
                }
                let Some(e) = el.as_expression() else {
                    return err(a.span, "array holes are not supported");
                };
                let v = self.expr_as_ty(e, elem, er)?;
                let slot = self.t();
                self.emit(format!("{slot} = call ptr @ts_array_push_slot(ptr {arr})"));
                self.emit(format!("store {ll} {}, ptr {slot}{tag}", v.v));
            }
            return Ok(Val { v: arr, ty: ty.clone(), repr: Repr::F64 });
        }
        let n = a.elements.len();
        let arr = self.t();
        self.emit(format!("{arr} = call ptr @ts_array_new(i64 {size}, i64 {n}, ptr null)"));
        if n > 0 {
            let d = self.array_data(&arr);
            let tag = self.elem_tbaa(elem, er);
            for (i, el) in a.elements.iter().enumerate() {
                let Some(e) = el.as_expression() else {
                    return err(a.span, "spread and holes are not supported in array literals");
                };
                let v = self.expr_as_ty(e, elem, er)?;
                let p = self.t();
                self.emit(format!("{p} = getelementptr inbounds {ll}, ptr {d}, i64 {i}"));
                self.emit(format!("store {ll} {}, ptr {p}{tag}", v.v));
            }
        }
        Ok(Val { v: arr, ty: ty.clone(), repr: Repr::F64 })
    }

    fn gen_new(&mut self, n: &'a NewExpression<'a>) -> R<Val> {
        let Expression::Identifier(id) = &n.callee else {
            return err(n.span, "`new` needs a class name");
        };
        let cname = id.name.as_str().to_string();

        if cname == "Promise" {
            let ty = self.a.ty.get(&n.node_id()).cloned().unwrap_or(Ty::Void);
            let inner = match &ty {
                Ty::Promise(t) => (**t).clone(),
                _ => Ty::Void,
            };
            let p = self.t();
            self.emit(format!("{p} = call ptr @ts_promise_new()"));
            // `resolve` is a closure whose environment is the promise itself.
            let thunk = if inner == Ty::Void {
                "@ts_resolve_void"
            } else if inner.is_ptr() {
                "@ts_resolve_ptr"
            } else {
                "@ts_resolve_f64"
            };
            let clo = self.t();
            self.emit(format!("{clo} = call ptr @ts_alloc(i64 16)"));
            self.emit(format!("store ptr {thunk}, ptr {clo}"));
            let pe = self.t();
            self.emit(format!("{pe} = getelementptr inbounds %TsClosure, ptr {clo}, i32 0, i32 1"));
            self.emit(format!("store ptr {p}, ptr {pe}"));
            let exec = self.expr(n.arguments[0].as_expression().unwrap())?;
            self.call_closure(&exec, vec![format!("ptr {clo}")], &Ty::Void)?;
            return Ok(Val { v: p, ty, repr: Repr::F64 });
        }
        if cname == "Map" || cname == "Set" {
            let ty = self.a.ty.get(&n.node_id()).cloned().unwrap_or(Ty::Num);
            let key = match &ty {
                Ty::Map(k, _) => (**k).clone(),
                Ty::Set(t) => (**t).clone(),
                _ => Ty::Str,
            };
            let is_str = (key == Ty::Str) as i32;
            let v = self.t();
            self.emit(format!("{v} = call ptr @ts_map_new(i32 {is_str}, ptr null)"));
            return Ok(Val { v, ty, repr: Repr::F64 });
        }
        if cname == "Array" {
            let ty = self.a.ty.get(&n.node_id()).cloned().unwrap_or(Ty::Array(Box::new(Ty::Num)));
            let Ty::Array(elem) = ty.clone() else { unreachable!() };
            let er = elem_repr_of(&elem);
            let (size, _) = elem.layout(er);
            let len = match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => self.as_repr(e, Repr::Int)?.v,
                None => "0".to_string(),
            };
            let arr = self.t();
            self.emit(format!("{arr} = call ptr @ts_array_new(i64 {size}, i64 {len}, ptr null)"));
            return Ok(Val { v: arr, ty, repr: Repr::F64 });
        }

        let info = self.a.classes[&cname].clone();
        let obj = if self.a.stack_new.contains(&n.node_id()) {
            // Proven not to escape: give it a frame slot instead of the heap.
            // SROA normally promotes the whole object into registers from here.
            let slot = self.alloca(&format!("obj.{cname}"), &format!("%C.{cname}"));
            self.emit(format!("store %C.{cname} zeroinitializer, ptr {slot}"));
            slot
        } else {
            let t = self.t();
            self.emit(format!("{t} = call ptr @ts_alloc(i64 {})", info.size));
            t
        };
        let ctor_params = info.ctor.clone().unwrap_or_default();
        let mut args = vec![format!("ptr {obj}")];
        for ((arg, r), pt) in n.arguments.iter().zip(&info.ctor_repr).zip(&ctor_params) {
            let Some(e) = arg.as_expression() else {
                return err(n.span, "spread arguments are not supported");
            };
            args.push(self.expr_as_ty(e, pt, *r)?.arg());
        }
        if ctor_params.len() > info.ctor_min {
            let given = n.arguments.len();
            for (t, r) in ctor_params.iter().zip(&info.ctor_repr).skip(given) {
                args.push(format!("{} zeroinitializer", t.ll_repr(*r)));
            }
            args.push(format!("i32 {given}"));
        }
        self.store_vtable(&cname, &obj);
        self.emit(format!("call void @ts.{cname}.ctor({})", args.join(", ")));
        Ok(Val { v: obj, ty: Ty::Class(cname), repr: Repr::F64 })
    }

    fn gen_static_member(&mut self, m: &'a StaticMemberExpression<'a>) -> R<Val> {
        let prop = m.property.name.as_str().to_string();
        if let Some(module) = self.module_of(&m.object) {
            return self.gen_module_property(&module, &prop, m.span);
        }
        if let Expression::Identifier(id) = &m.object {
            if let Some(sym) = self.sym_of(id) {
                if let Some((module, member)) = self.a.imports.get(&sym).cloned() {
                    return self.gen_module_property(&module, &member, m.span);
                }
            }
        }
        if let Expression::Identifier(id) = &m.object {
            if id.name.as_str() == "Math" && self.sym_of(id).is_none() {
                let c = match prop.as_str() {
                    "PI" => std::f64::consts::PI,
                    "E" => std::f64::consts::E,
                    "LN2" => std::f64::consts::LN_2,
                    "LN10" => std::f64::consts::LN_10,
                    "SQRT2" => std::f64::consts::SQRT_2,
                    "SQRT1_2" => std::f64::consts::FRAC_1_SQRT_2,
                    "LOG2E" => std::f64::consts::LOG2_E,
                    "LOG10E" => std::f64::consts::LOG10_E,
                    _ => return err(m.span, format!("`Math.{prop}` is not supported")),
                };
                return Ok(Val { v: fpconst(c), ty: Ty::Num, repr: Repr::F64 });
            }
            if id.name.as_str() == "Number" && self.sym_of(id).is_none() {
                let c = match prop.as_str() {
                    "MAX_SAFE_INTEGER" => 9007199254740991.0,
                    "MIN_SAFE_INTEGER" => -9007199254740991.0,
                    "MAX_VALUE" => f64::MAX,
                    "MIN_VALUE" => 5e-324,
                    "EPSILON" => f64::EPSILON,
                    "POSITIVE_INFINITY" => f64::INFINITY,
                    "NEGATIVE_INFINITY" => f64::NEG_INFINITY,
                    "NaN" => f64::NAN,
                    _ => return err(m.span, format!("`Number.{prop}` is not supported")),
                };
                return Ok(Val { v: fpconst(c), ty: Ty::Num, repr: Repr::F64 });
            }
        }
        let obj = self.expr(&m.object)?;
        if m.optional && obj.ty.is_opt() {
            let result = self.a.ty.get(&m.node_id()).cloned().unwrap_or(Ty::Num);
            let some = self.label("opt.some");
            let none = self.label("opt.none");
            let done = self.label("opt.done");
            let a = self.t();
            self.emit(format!("{a} = icmp eq ptr {}, null", obj.v));
            let b = self.t();
            self.emit(format!("{b} = icmp eq ptr {}, @ts.null", obj.v));
            let n = self.t();
            self.emit(format!("{n} = or i1 {a}, {b}"));
            self.term(format!("br i1 {n}, label %{none}, label %{some}"));
            self.place(&some);
            let inner_ty = obj.ty.inner().clone();
            let base = Val { v: obj.v.clone(), ty: inner_ty, repr: obj.repr };
            let v = self.gen_member_on(&base, &prop, &result, m.span)?;
            let v = self.to_ty(v, &result, Repr::F64);
            let sb = self.blk.clone();
            self.term(format!("br label %{done}"));
            self.place(&none);
            let nb = self.blk.clone();
            self.term(format!("br label %{done}"));
            self.place(&done);
            let phi = self.t();
            self.emit(format!("{phi} = phi ptr [ {}, %{sb} ], [ null, %{nb} ]", v.v));
            return Ok(Val { v: phi, ty: result, repr: Repr::F64 });
        }
        match (obj.ty.inner(), prop.as_str()) {
            (Ty::Array(_), "length") => {
                let n = self.array_len(&obj.v);
                Ok(Val { v: n, ty: Ty::Num, repr: Repr::Int })
            }
            (Ty::Map(..), "size") | (Ty::Set(_), "size") => {
                let v = self.call_rt("ts_map_size", &[format!("ptr {}", obj.v)], "double");
                Ok(Val { v, ty: Ty::Num, repr: Repr::F64 })
            }
            (Ty::Str, "length") => {
                let n = self.call_rt("ts_str_u16_len", &[format!("ptr {}", obj.v)], "i64");
                Ok(Val { v: n, ty: Ty::Num, repr: Repr::Int })
            }
            (Ty::Shape(i), _) => {
                let sh = self.a.shapes[*i as usize].clone();
                let Some((idx, f)) = sh.field(&prop) else {
                    return err(m.span, format!("object has no property `{prop}`"));
                };
                let (fty, frepr) = (f.ty.clone(), f.repr);
                let p = self.t();
                self.emit(format!(
                    "{p} = getelementptr inbounds %S.{i}, ptr {}, i32 0, i32 {idx}",
                    obj.v
                ));
                let tag = self.tbaa_tag(&format!("ts.prop.{i}.{prop}"));
                let ll = fty.ll_repr(frepr);
                let v = self.t();
                self.emit(format!("{v} = load {ll}, ptr {p}{tag}"));
                Ok(Val { v, ty: fty, repr: frepr })
            }
            (Ty::Class(cname), _) => {
                if let Some(g) = self.a.classes[cname].getters.get(&prop).cloned() {
                    let recv = obj.clone();
                    return self.gen_accessor_call(&g, &recv, None);
                }
                let Some((idx, f)) = self.a.classes[cname].field(&prop) else {
                    return err(m.span, format!("`{cname}` has no property `{prop}`"));
                };
                let (fty, frepr) = (f.ty.clone(), f.repr);
                let p = self.t();
                self.emit(format!(
                    "{p} = getelementptr inbounds %C.{cname}, ptr {}, i32 0, i32 {}",
                    obj.v,
                    self.field_index(cname, idx)
                ));
                let tag = self.tbaa_tag(&format!("ts.field.{cname}.{prop}"));
                let ll = fty.ll_repr(frepr);
                let v = self.t();
                self.emit(format!("{v} = load {ll}, ptr {p}{tag}"));
                Ok(Val { v, ty: fty, repr: frepr })
            }
            // A tuple's length is fixed by its type.
            (Ty::Tuple(es), "length") => {
                let n = es.len();
                Ok(Val { v: n.to_string(), ty: Ty::Num, repr: Repr::Int })
            }
            (t, _) => err(m.span, format!("`{t}` has no property `{prop}`")),
        }
    }

    fn gen_call(&mut self, c: &'a CallExpression<'a>) -> R<Val> {
        if matches!(&c.callee, Expression::Super(_)) {
            // The base constructor runs on the same object.
            let Some(cls) = self.cur_class.clone() else {
                return err(c.span, "`super()` outside a constructor");
            };
            let Some(base) = self.a.classes[&cls].base.clone() else {
                return err(c.span, "no base class");
            };
            let this = self.this_slot.clone().unwrap();
            let obj = self.load(&this.ptr, "ptr");
            let info = self.a.classes[&base].clone();
            let params = info.ctor.clone().unwrap_or_default();
            let mut args = vec![format!("ptr {obj}")];
            for ((arg, r), pt) in c.arguments.iter().zip(&info.ctor_repr).zip(&params) {
                let Some(e) = arg.as_expression() else { continue };
                args.push(self.expr_as_ty(e, pt, *r)?.arg());
            }
            if params.len() > info.ctor_min {
                let given = c.arguments.len();
                for (t, r) in params.iter().zip(&info.ctor_repr).skip(given) {
                    args.push(format!("{} zeroinitializer", t.ll_repr(*r)));
                }
                args.push(format!("i32 {given}"));
            }
            self.emit(format!("call void @ts.{base}.ctor({})", args.join(", ")));
            return Ok(Val { v: String::new(), ty: Ty::Void, repr: Repr::F64 });
        }
        if let Expression::StaticMemberExpression(m) = &c.callee {
            let prop = m.property.name.as_str().to_string();
            if matches!(&m.object, Expression::Super(_)) {
                // A `super.m()` call is non-virtual by definition.
                let Some(cls) = self.cur_class.clone() else {
                    return err(m.span, "`super` outside a class");
                };
                let Some(base) = self.a.classes[&cls].base.clone() else {
                    return err(m.span, "no base class");
                };
                let Some(sig) = self.a.classes[&base].methods.get(&prop).cloned() else {
                    return err(m.span, format!("`{base}` has no method `{prop}`"));
                };
                let this = self.this_slot.clone().unwrap();
                let obj = self.load(&this.ptr, "ptr");
                let mut args = vec![format!("ptr {obj}")];
                for ((arg, r), pt) in
                    c.arguments.iter().zip(&sig.param_repr).zip(&sig.params)
                {
                    let Some(e) = arg.as_expression() else { continue };
                    args.push(self.expr_as_ty(e, pt, *r)?.arg());
                }
                return self.emit_call(&sig.ll_name, args, sig.ret, sig.ret_repr);
            }
            if let Some(module) = self.module_of(&m.object) {
                return self.gen_module_call(&module, &prop, c);
            }
            if let Expression::Identifier(obj) = &m.object {
                if self.sym_of(obj).is_none() {
                    match obj.name.as_str() {
                        "console" if matches!(prop.as_str(), "log" | "error" | "warn" | "info") => {
                            let to_err = prop != "log" && prop != "info";
                            return self.gen_console_log_to(c, to_err);
                        }
                        "Date" if prop == "now" => {
                            let t = self.t();
                            self.emit(format!("{t} = call i64 @ts_now_ms()"));
                            return Ok(Val { v: t, ty: Ty::Num, repr: Repr::Int });
                        }
                        "Math" => return self.gen_math(c, &prop),
                        "Number" => return self.gen_number_static(&prop, c),
                        "Object" => return self.gen_object_static(&prop, c),
                        "Promise" => return self.gen_promise_static(&prop, c),
                        "Array" if prop == "from" => {
                            let v = self.expr(c.arguments[0].as_expression().unwrap())?;
                            return self.to_array(&v, c.span);
                        }
                        _ => {}
                    }
                }
            }
            return self.gen_method_call(c, m);
        }
        if let Expression::Identifier(id) = &c.callee {
            if let Some(sym) = self.sym_of(id) {
                if let Some((module, member)) = self.a.imports.get(&sym).cloned() {
                    return self.gen_module_call(&module, &member, c);
                }
            }
            let name = id.name.as_str().to_string();
            let shadowed = self.sym_of(id).is_some_and(|s| self.lookup(s).is_some());
            if self.sym_of(id).is_none() {
                if let Some(v) = self.gen_global_fn(&name, c)? {
                    return Ok(v);
                }
            }
            if !shadowed {
                if let Some(sig) = self.a.fns.get(&name).cloned() {
                    let mut args = Vec::new();
                    for ((arg, r), pt) in
                        c.arguments.iter().zip(&sig.param_repr).zip(&sig.params)
                    {
                        let Some(e) = arg.as_expression() else {
                            return err(c.span, "spread arguments are not supported");
                        };
                        args.push(self.expr_as_ty(e, pt, *r)?.arg());
                    }
                    if sig.params.len() > sig.min_args {
                        let given = c.arguments.len();
                        for t in sig.params.iter().skip(given) {
                            args.push(format!("{} zeroinitializer", t.ll_repr(Repr::F64)));
                        }
                        args.push(format!("i32 {given}"));
                    }
                    if sig.is_async {
                        // The LLVM function returns the promise; the TS type
                        // is `Promise<ret>`.
                        let t = self.t();
                        self.emit(format!("{t} = call ptr {}({})", sig.ll_name, args.join(", ")));
                        return Ok(Val {
                            v: t,
                            ty: Ty::Promise(Box::new(sig.ret.clone())),
                            repr: Repr::F64,
                        });
                    }
                    return self.emit_call(&sig.ll_name, args, sig.ret, sig.ret_repr);
                }
            }
        }
        let f = self.expr(&c.callee)?;
        let Ty::Fn(ft) = f.ty.inner().clone() else {
            return err(c.span, format!("`{}` is not callable", f.ty));
        };
        let mut args = Vec::new();
        for (arg, want) in c.arguments.iter().zip(&ft.params) {
            let Some(e) = arg.as_expression() else {
                return err(c.span, "spread arguments are not supported");
            };
            let v = self.expr(e)?;
            let v = if want.is_num() { self.coerce(v, Repr::F64) } else { v };
            args.push(format!("{} {}", if want.is_num() { "double" } else { want.ll() }, v.v));
        }
        self.call_closure(&f, args, &ft.ret)
    }

    fn emit_call(&mut self, target: &str, args: Vec<String>, ret: Ty, rr: Repr) -> R<Val> {
        if ret == Ty::Void {
            self.emit(format!("call void {target}({})", args.join(", ")));
            Ok(Val { v: String::new(), ty: Ty::Void, repr: Repr::F64 })
        } else {
            let t = self.t();
            self.emit(format!("{t} = call {} {target}({})", ret.ll_repr(rr), args.join(", ")));
            Ok(Val { v: t, ty: ret, repr: rr })
        }
    }

    fn gen_method_call(
        &mut self,
        c: &'a CallExpression<'a>,
        m: &'a StaticMemberExpression<'a>,
    ) -> R<Val> {
        let prop = m.property.name.as_str().to_string();
        let obj = self.expr(&m.object)?;

        // `a?.m()` must not evaluate the call at all when `a` is nullish.
        if (m.optional || c.optional) && obj.ty.is_opt() {
            let result = self.a.ty.get(&c.node_id()).cloned().unwrap_or(Ty::Void);
            let some = self.label("optc.some");
            let none = self.label("optc.none");
            let done = self.label("optc.done");
            let a = self.t();
            self.emit(format!("{a} = icmp eq ptr {}, null", obj.v));
            let b = self.t();
            self.emit(format!("{b} = icmp eq ptr {}, @ts.null", obj.v));
            let n = self.t();
            self.emit(format!("{n} = or i1 {a}, {b}"));
            self.term(format!("br i1 {n}, label %{none}, label %{some}"));
            self.place(&some);
            let base = Val { v: obj.v.clone(), ty: obj.ty.inner().clone(), repr: obj.repr };
            let v = self.gen_method_on(&base, &prop, c, m)?;
            let v = self.to_ty(v, &result, Repr::F64);
            let sb = self.blk.clone();
            self.term(format!("br label %{done}"));
            self.place(&none);
            let nb = self.blk.clone();
            self.term(format!("br label %{done}"));
            self.place(&done);
            if result == Ty::Void {
                return Ok(Val { v: String::new(), ty: Ty::Void, repr: Repr::F64 });
            }
            let phi = self.t();
            self.emit(format!("{phi} = phi ptr [ {}, %{sb} ], [ null, %{nb} ]", v.v));
            return Ok(Val { v: phi, ty: result, repr: Repr::F64 });
        }
        self.gen_method_on(&obj, &prop, c, m)
    }

    fn gen_method_on(
        &mut self,
        obj: &Val,
        prop: &str,
        c: &'a CallExpression<'a>,
        m: &'a StaticMemberExpression<'a>,
    ) -> R<Val> {
        let prop = prop.to_string();
        let obj = obj.clone();
        let recv = obj.ty.inner().clone();

        if let Ty::Array(elem) = &recv {
            let e = (**elem).clone();
            match prop.as_str() {
                "map" | "find" => {
                    let cb = self.expr(c.arguments[0].as_expression().unwrap())?;
                    let op = if prop == "map" { Iter::Map } else { Iter::Find };
                    return self.gen_iter(&obj, &e, &cb, op, None, e.clone());
                }
                "reduce" => {
                    let init = self.expr(c.arguments[1].as_expression().unwrap())?;
                    let cb = self.expr(c.arguments[0].as_expression().unwrap())?;
                    return self.gen_iter(&obj, &e, &cb, Iter::Reduce, Some(init), e.clone());
                }
                _ => {}
            }
            if let Some(sg) = crate::builtins::array_method(&e, &prop) {
                return self.gen_array_method(&obj, &e, &prop, c, &sg);
            }
        }
        if let Ty::Iter(e) = &recv {
            if prop == "next" {
                let elem = (**e).clone();
                let shape = self.a.ty.get(&c.node_id()).cloned().unwrap_or(Ty::Void);
                return self.gen_iter_next(&obj, &elem, &shape);
            }
            return err(m.span, format!("`{recv}` has no method `{prop}`"));
        }
        if recv == Ty::Str {
            if let Some(sg) = crate::builtins::string_method(&prop) {
                return self.gen_string_method(&obj, &prop, c, &sg);
            }
        }
        if recv == Ty::Num {
            let a = if c.arguments.is_empty() {
                None
            } else {
                Some(self.expr_as_ty(c.arguments[0].as_expression().unwrap(), &Ty::Num, Repr::F64)?)
            };
            let d = self.coerce(obj.clone(), Repr::F64);
            return Ok(match prop.as_str() {
                "toFixed" => {
                    let digits = a.map(|v| v.v).unwrap_or_else(|| "0.0".into());
                    let v = self.call_rt("ts_num_to_fixed", &[format!("double {}", d.v), format!("double {digits}")], "ptr");
                    Val { v, ty: Ty::Str, repr: Repr::F64 }
                }
                "toString" => {
                    let v = self.call_rt("ts_num_to_str", &[format!("double {}", d.v)], "ptr");
                    Val { v, ty: Ty::Str, repr: Repr::F64 }
                }
                _ => return err(m.span, format!("`Number.{prop}` is not implemented")),
            });
        }
        if matches!(recv, Ty::Map(..) | Ty::Set(_)) {
            return self.gen_collection_method(&obj, &recv, &prop, c);
        }

        let Ty::Class(cname) = recv else {
            return err(m.span, format!("`{}` has no method `{prop}`", obj.ty));
        };
        let Some(sig) = self.a.classes[&cname].methods.get(&prop).cloned() else {
            return err(m.span, format!("`{cname}` has no method `{prop}`"));
        };
        let mut args = vec![format!("ptr {}", obj.v)];
        for ((arg, r), pt) in c.arguments.iter().zip(&sig.param_repr).zip(&sig.params) {
            let Some(e) = arg.as_expression() else {
                return err(c.span, "spread arguments are not supported");
            };
            args.push(self.expr_as_ty(e, pt, *r)?.arg());
        }
        if sig.params.len() > sig.min_args {
            let given = c.arguments.len();
            for (t, r) in sig.params.iter().zip(&sig.param_repr).skip(given) {
                args.push(format!("{} zeroinitializer", t.ll_repr(*r)));
            }
            args.push(format!("i32 {given}"));
        }
        self.gen_class_call(&cname, &prop, &obj, args, m.span)
    }

    /// Map and Set share one hash table; a Set is a Map whose values are
    /// ignored. Keys are passed as a `(double, ptr)` pair and the runtime uses
    /// whichever the table was created for.
    fn map_key(&mut self, k: &Val) -> R<String> {
        Ok(if k.ty == Ty::Str {
            format!("double 0.0, ptr {}", k.v)
        } else {
            let d = self.coerce(k.clone(), Repr::F64);
            format!("double {}, ptr null", d.v)
        })
    }

    fn to_bits(&mut self, v: &Val) -> String {
        let t = self.t();
        match (&v.ty, v.repr) {
            (Ty::Num, Repr::F64) => self.emit(format!("{t} = bitcast double {} to i64", v.v)),
            (Ty::Num, Repr::Int) => return v.v.clone(),
            (Ty::Bool, _) => self.emit(format!("{t} = zext i1 {} to i64", v.v)),
            _ => self.emit(format!("{t} = ptrtoint ptr {} to i64", v.v)),
        }
        t
    }

    fn from_bits(&mut self, bits: &str, ty: &Ty, repr: Repr) -> String {
        let t = self.t();
        match (ty, repr) {
            (Ty::Num, Repr::F64) => self.emit(format!("{t} = bitcast i64 {bits} to double")),
            (Ty::Num, Repr::Int) => return bits.to_string(),
            (Ty::Bool, _) => self.emit(format!("{t} = trunc i64 {bits} to i1")),
            _ => self.emit(format!("{t} = inttoptr i64 {bits} to ptr")),
        }
        t
    }

    fn gen_collection_method(
        &mut self,
        obj: &Val,
        recv: &Ty,
        prop: &str,
        c: &'a CallExpression<'a>,
    ) -> R<Val> {
        let (kty, vty) = match recv {
            Ty::Map(k, v) => ((**k).clone(), (**v).clone()),
            Ty::Set(t) => ((**t).clone(), (**t).clone()),
            _ => unreachable!(),
        };
        let is_set = matches!(recv, Ty::Set(_));
        let arg0 = match c.arguments.first().and_then(|a| a.as_expression()) {
            Some(e) => Some(self.expr_as_ty(e, &kty, Repr::F64)?),
            None => None,
        };
        let mp = format!("ptr {}", obj.v);
        match prop {
            "set" | "add" => {
                let key = self.map_key(arg0.as_ref().unwrap())?;
                let slot = self.call_rt("ts_map_insert", &[mp, key], "ptr");
                let bits = if is_set {
                    "0".to_string()
                } else {
                    let v = self.expr_as_ty(
                        c.arguments[1].as_expression().unwrap(),
                        &vty,
                        Repr::F64,
                    )?;
                    self.to_bits(&v)
                };
                self.emit(format!("store i64 {bits}, ptr {slot}"));
                Ok(obj.clone())
            }
            "has" => {
                let key = self.map_key(arg0.as_ref().unwrap())?;
                let slot = self.call_rt("ts_map_slot", &[mp, key], "ptr");
                let b = self.t();
                self.emit(format!("{b} = icmp ne ptr {slot}, null"));
                Ok(Val { v: b, ty: Ty::Bool, repr: Repr::F64 })
            }
            "delete" => {
                let key = self.map_key(arg0.as_ref().unwrap())?;
                let r = self.call_rt("ts_map_delete", &[mp, key], "i32");
                Ok(self.i32_to_bool(&r))
            }
            "clear" => {
                self.emit(format!("call void @ts_map_clear({mp})"));
                Ok(Val { v: String::new(), ty: Ty::Void, repr: Repr::F64 })
            }
            "entries" => {
                let arr = self.gen_map_entries(obj, &kty, &vty, c.span)?;
                let it = self.call_rt("ts_iter_new", &[format!("ptr {}", arr.v)], "ptr");
                Ok(Val {
                    v: it,
                    ty: Ty::Iter(Box::new(Ty::Tuple(vec![kty, vty]))),
                    repr: Repr::F64,
                })
            }
            "keys" => {
                let a = self.call_rt("ts_map_keys", &[mp], "ptr");
                let v = self.call_rt("ts_iter_new", &[format!("ptr {a}")], "ptr");
                Ok(Val { v, ty: Ty::Iter(Box::new(kty)), repr: Repr::F64 })
            }
            "values" => {
                let f = if is_set { "ts_map_keys" } else { "ts_map_values" };
                let a = self.call_rt(f, &[mp], "ptr");
                let v = self.call_rt("ts_iter_new", &[format!("ptr {a}")], "ptr");
                Ok(Val { v, ty: Ty::Iter(Box::new(vty)), repr: Repr::F64 })
            }
            "get" => {
                let key = self.map_key(arg0.as_ref().unwrap())?;
                let slot = self.call_rt("ts_map_slot", &[mp, key], "ptr");
                let found = self.label("map.found");
                let miss = self.label("map.miss");
                let done = self.label("map.done");
                let isnull = self.t();
                self.emit(format!("{isnull} = icmp eq ptr {slot}, null"));
                self.term(format!("br i1 {isnull}, label %{miss}, label %{found}"));
                self.place(&found);
                let bits = self.load(&slot, "i64");
                let raw = self.from_bits(&bits, &vty, Repr::F64);
                let boxed = if vty.is_ptr() {
                    raw
                } else {
                    let b = self.t();
                    self.emit(format!("{b} = call ptr @ts_alloc(i64 8)"));
                    self.emit(format!("store {} {raw}, ptr {b}", vty.ll_repr(Repr::F64)));
                    b
                };
                let fb = self.blk.clone();
                self.term(format!("br label %{done}"));
                self.place(&miss);
                let mb = self.blk.clone();
                self.term(format!("br label %{done}"));
                self.place(&done);
                let phi = self.t();
                self.emit(format!(
                    "{phi} = phi ptr [ {boxed}, %{fb} ], [ null, %{mb} ]"
                ));
                Ok(Val { v: phi, ty: vty.opt(), repr: Repr::F64 })
            }
            _ => err(c.span, format!("collection method `{prop}` is not implemented")),
        }
    }

    fn gen_math(&mut self, c: &'a CallExpression<'a>, name: &str) -> R<Val> {
        let want = self.a.repr.get(&c.node_id()).copied().unwrap_or(Repr::F64);
        if let Some((_, intr)) = MATH_UNARY.iter().find(|(n, _)| *n == name) {
            let a = self.as_repr(c.arguments[0].as_expression().unwrap(), Repr::F64)?;
            self.intrinsics.insert(intr);
            let t = self.t();
            self.emit(format!("{t} = call double @llvm.{intr}.f64(double {})", a.v));
            let out = Val { v: t, ty: Ty::Num, repr: Repr::F64 };
            return Ok(self.coerce(out, want));
        }
        if let Some((_, intr)) = MATH_BINARY.iter().find(|(n, _)| *n == name) {
            // Integer min/max/abs stay in the integer domain: no round trip
            // through double, and no NaN question to answer.
            if want == Repr::Int && matches!(name, "min" | "max") {
                let a = self.as_repr(c.arguments[0].as_expression().unwrap(), Repr::Int)?;
                let b = self.as_repr(c.arguments[1].as_expression().unwrap(), Repr::Int)?;
                let pred = if name == "min" { "slt" } else { "sgt" };
                let cmp = self.t();
                self.emit(format!("{cmp} = icmp {pred} i64 {}, {}", a.v, b.v));
                let t = self.t();
                self.emit(format!("{t} = select i1 {cmp}, i64 {}, i64 {}", a.v, b.v));
                return Ok(Val { v: t, ty: Ty::Num, repr: Repr::Int });
            }
            let a = self.as_repr(c.arguments[0].as_expression().unwrap(), Repr::F64)?;
            let b = self.as_repr(c.arguments[1].as_expression().unwrap(), Repr::F64)?;
            self.intrinsics.insert(intr);
            let t = self.t();
            self.emit(format!(
                "{t} = call double @llvm.{intr}.f64(double {}, double {})",
                a.v, b.v
            ));
            let t = if matches!(name, "min" | "max") {
                // `llvm.minnum`/`maxnum` return the non-NaN operand; JS
                // returns NaN if either input is NaN.
                let nan = self.t();
                self.emit(format!("{nan} = fcmp uno double {}, {}", a.v, b.v));
                let sel = self.t();
                self.emit(format!(
                    "{sel} = select i1 {nan}, double {}, double {t}",
                    fpconst(f64::NAN)
                ));
                sel
            } else {
                t
            };
            let out = Val { v: t, ty: Ty::Num, repr: Repr::F64 };
            return Ok(self.coerce(out, want));
        }
        if name == "imul" {
            let a = self.as_repr(c.arguments[0].as_expression().unwrap(), Repr::Int)?;
            let b = self.as_repr(c.arguments[1].as_expression().unwrap(), Repr::Int)?;
            let at = self.t();
            self.emit(format!("{at} = trunc i64 {} to i32", a.v));
            let bt = self.t();
            self.emit(format!("{bt} = trunc i64 {} to i32", b.v));
            let m = self.t();
            self.emit(format!("{m} = mul i32 {at}, {bt}"));
            let x = self.t();
            self.emit(format!("{x} = sext i32 {m} to i64"));
            return Ok(Val { v: x, ty: Ty::Num, repr: Repr::Int });
        }
        if name == "sign" {
            let arg = c.arguments[0].as_expression().unwrap();
            let a = self.as_repr(arg, Repr::Int)?;
            let gt = self.t();
            self.emit(format!("{gt} = icmp sgt i64 {}, 0", a.v));
            let lt = self.t();
            self.emit(format!("{lt} = icmp slt i64 {}, 0", a.v));
            let s1 = self.t();
            self.emit(format!("{s1} = select i1 {lt}, i64 -1, i64 0"));
            let s2 = self.t();
            self.emit(format!("{s2} = select i1 {gt}, i64 1, i64 {s1}"));
            return Ok(Val { v: s2, ty: Ty::Num, repr: Repr::Int });
        }
        if name == "round" {
            let arg = c.arguments[0].as_expression().unwrap();
            if self.repr_of(arg) == Repr::Int && want == Repr::Int {
                return self.as_repr(arg, Repr::Int);
            }
            let a = self.as_repr(arg, Repr::F64)?;
            self.intrinsics.insert("floor");
            let h = self.t();
            self.emit(format!("{h} = fadd double {}, 5.000000e-01", a.v));
            let t = self.t();
            self.emit(format!("{t} = call double @llvm.floor.f64(double {h})"));
            let out = Val { v: t, ty: Ty::Num, repr: Repr::F64 };
            return Ok(self.coerce(out, want));
        }
        if name == "abs" {
            let arg = c.arguments[0].as_expression().unwrap();
            if want == Repr::Int {
                let a = self.as_repr(arg, Repr::Int)?;
                let neg = self.t();
                self.emit(format!("{neg} = sub nsw i64 0, {}", a.v));
                let cmp = self.t();
                self.emit(format!("{cmp} = icmp slt i64 {}, 0", a.v));
                let t = self.t();
                self.emit(format!("{t} = select i1 {cmp}, i64 {neg}, i64 {}", a.v));
                return Ok(Val { v: t, ty: Ty::Num, repr: Repr::Int });
            }
        }
        err(c.span, format!("`Math.{name}` is not supported"))
    }

    fn gen_console_log_to(&mut self, c: &'a CallExpression<'a>, to_err: bool) -> R<Val> {
        // Arguments are evaluated before anything is printed, so a `throw` in
        // the middle of an argument list cannot leave a half-written line.
        let mut vals = Vec::new();
        for arg in &c.arguments {
            let Some(e) = arg.as_expression() else {
                return err(c.span, "spread arguments are not supported");
            };
            vals.push((self.expr_at(e)?, e.span()));
        }
        self.emit(if to_err { "call void @ts_err_begin()" } else { "call void @ts_log_begin()" });
        for (v, span) in vals {
            // `T | null` prints as JS does: the value, or the word null.
            if v.ty.is_opt() {
                let inner = v.ty.inner().clone();
                let nn = self.label("log.some");
                let undef_l = self.label("log.undef");
                let null_l = self.label("log.null");
                let maybe = self.label("log.maybe");
                let done = self.label("log.done");
                let c = self.t();
                self.emit(format!("{c} = icmp eq ptr {}, null", v.v));
                self.term(format!("br i1 {c}, label %{undef_l}, label %{maybe}"));
                self.place(&maybe);
                let c2 = self.t();
                self.emit(format!("{c2} = icmp eq ptr {}, @ts.null", v.v));
                self.term(format!("br i1 {c2}, label %{null_l}, label %{nn}"));
                self.place(&nn);
                let unwrapped = self.to_ty(v.clone(), &inner, Repr::F64);
                self.log_one(&unwrapped, span)?;
                self.term(format!("br label %{done}"));
                self.place(&undef_l);
                let gu = self.intern("undefined");
                self.emit(format!("call void @ts_log_str(ptr {gu})"));
                self.term(format!("br label %{done}"));
                self.place(&null_l);
                let gn = self.intern("null");
                self.emit(format!("call void @ts_log_str(ptr {gn})"));
                self.term(format!("br label %{done}"));
                self.place(&done);
                continue;
            }
            if v.ty == Ty::Undef {
                let g = self.intern("undefined");
                self.emit(format!("call void @ts_log_str(ptr {g})"));
                continue;
            }
            if v.ty == Ty::Null {
                let g = self.intern("null");
                self.emit(format!("call void @ts_log_str(ptr {g})"));
                continue;
            }
            self.log_one(&v, span)?;
        }
        self.emit(if to_err { "call void @ts_err_end()" } else { "call void @ts_log_end()" });
        Ok(Val { v: String::new(), ty: Ty::Void, repr: Repr::F64 })
    }

    fn log_one(&mut self, v: &Val, span: Span) -> R<()> {
        {
            match (&v.ty, v.repr) {
                (Ty::Num, Repr::Int) => self.emit(format!("call void @ts_log_int(i64 {})", v.v)),
                (Ty::Num, Repr::F64) => self.emit(format!("call void @ts_log_num(double {})", v.v)),
                (Ty::Str, _) => self.emit(format!("call void @ts_log_str(ptr {})", v.v)),
                (Ty::Bool, _) => {
                    let z = self.t();
                    self.emit(format!("{z} = zext i1 {} to i32", v.v));
                    self.emit(format!("call void @ts_log_bool(i32 {z})"));
                }
                (t, _) => return err(span, format!("console.log cannot print a `{t}`")),
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------- helpers

fn sanitize(name: &str) -> String {
    name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' }).collect()
}

/// LLVM accepts a hex bit pattern for doubles, which is exact for every value.
fn fpconst(x: f64) -> String {
    format!("0x{:016X}", x.to_bits())
}

fn escape(bytes: &[u8]) -> String {
    let mut s = String::new();
    for &b in bytes {
        if b == b'"' || b == b'\\' || !(0x20..0x7f).contains(&b) {
            let _ = write!(s, "\\{b:02X}");
        } else {
            s.push(b as char);
        }
    }
    s
}

// ------------------------------------------------------------- closures

impl<'a> Lower<'a> {
    /// Address of the value a slot names. A boxed slot holds a pointer to a
    /// heap cell, so one extra load gets to the value itself.
    fn lookup(&self, sym: SymbolId) -> Option<Slot> {
        self.vars.get(&sym).or_else(|| self.globals.get(&sym)).cloned()
    }

    fn slot_addr(&mut self, s: &Slot) -> String {
        if s.boxed {
            self.load(&s.ptr, "ptr")
        } else {
            s.ptr.clone()
        }
    }

    fn slot_load(&mut self, s: &Slot) -> String {
        let a = self.slot_addr(s);
        let ll = s.ty.ll_repr(s.repr);
        self.load(&a, ll)
    }

    fn slot_store(&mut self, s: &Slot, v: &str, tag: &str) {
        let a = self.slot_addr(s);
        self.emit(format!("store {} {v}, ptr {a}{tag}", s.ty.ll_repr(s.repr)));
    }

    /// Declares a local, giving it a heap cell if a closure captures and
    /// mutates it.
    fn declare_local(&mut self, sym: SymbolId, name: &str, ty: Ty, repr: Repr) -> Slot {
        let ll = ty.ll_repr(repr);
        let boxed = self.a.boxed.contains(&sym);
        let slot = if boxed {
            let p = self.alloca(name, "ptr");
            let cell = self.t();
            self.emit(format!("{cell} = call ptr @ts_alloc(i64 8)"));
            self.emit(format!("store ptr {cell}, ptr {p}"));
            Slot { ptr: p, ty, repr, boxed: true }
        } else {
            Slot { ptr: self.alloca(name, ll), ty, repr, boxed: false }
        };
        self.vars.insert(sym, slot.clone());
        slot
    }

    fn save_fn(&mut self) -> FnState {
        FnState {
            body: std::mem::take(&mut self.body),
            allocas: std::mem::take(&mut self.allocas),
            tmp: std::mem::replace(&mut self.tmp, 0),
            blk: std::mem::replace(&mut self.blk, "entry".into()),
            terminated: std::mem::replace(&mut self.terminated, false),
            vars: std::mem::take(&mut self.vars),
            cur_ret: std::mem::replace(&mut self.cur_ret, (Ty::Void, Repr::F64)),
            cur_class: self.cur_class.take(),
            this_slot: self.this_slot.take(),
            loops: std::mem::take(&mut self.loops),
            try_depth: std::mem::replace(&mut self.try_depth, 0),
            finallys: self.finallys.len(),
        }
    }

    fn restore_fn(&mut self, st: FnState) {
        self.body = st.body;
        self.allocas = st.allocas;
        self.tmp = st.tmp;
        self.blk = st.blk;
        self.terminated = st.terminated;
        self.vars = st.vars;
        self.cur_ret = st.cur_ret;
        self.cur_class = st.cur_class;
        self.this_slot = st.this_slot;
        self.loops = st.loops;
        self.try_depth = st.try_depth;
        self.finallys.truncate(st.finallys);
    }

    fn gen_lambda(
        &mut self,
        node: NodeId,
        params: &'a FormalParameters<'a>,
        body: LamBodyRef<'a>,
        span: Span,
    ) -> R<Val> {
        let lam = self.a.lambdas[&node].clone();
        let env_name = format!("%Env.{}", lam.ll_name.trim_start_matches("@lambda."));

        // Slot descriptions of the captured variables, read in the frame that
        // is creating the closure.
        let outer: Vec<Slot> = lam
            .captures
            .iter()
            .map(|c| self.lookup(*c))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| Error {
                span,
                msg: "a captured variable is not in scope here".into(),
            })?;
        let env_fields: Vec<String> = outer
            .iter()
            .map(|s| if s.boxed { "ptr".to_string() } else { s.ty.ll_repr(s.repr).to_string() })
            .collect();
        self.env_defs
            .push(format!("{env_name} = type {{ {} }}\n", env_fields.join(", ")));
        let env_size: u64 = 8 * env_fields.len().max(1) as u64;

        // --- emit the lifted function
        let saved_out = std::mem::take(&mut self.out);
        let st = self.save_fn();
        self.cur_ret = (lam.ret.clone(), lam.ret_repr);

        let mut decls = vec!["ptr %env".to_string()];
        for (i, (cap, slot)) in lam.captures.iter().zip(&outer).enumerate() {
            let p = self.t();
            self.emit(format!(
                "{p} = getelementptr inbounds {env_name}, ptr %env, i32 0, i32 {i}"
            ));
            self.vars.insert(
                *cap,
                Slot { ptr: p, ty: slot.ty.clone(), repr: slot.repr, boxed: slot.boxed },
            );
        }
        for (i, (ty, r)) in lam.params.iter().zip(&lam.param_repr).enumerate() {
            let ll = ty.ll_repr(*r);
            let Some(p) = params.items.get(i) else {
                // A parameter the callback chose not to name.
                decls.push(format!("{ll} %unused{i}"));
                continue;
            };
            let BindingPattern::BindingIdentifier(id) = &p.pattern else {
                let arg = format!("%arg.pat{i}");
                decls.push(format!("{ll} {arg}"));
                let src = Val { v: arg, ty: ty.clone(), repr: *r };
                self.destructure(&p.pattern, &src)?;
                continue;
            };
            let arg = format!("%arg.{}", sanitize(id.name.as_str()));
            decls.push(format!("{ll} {arg}"));
            if let Some(sym) = id.symbol_id.get() {
                let slot = self.declare_local(sym, id.name.as_str(), ty.clone(), *r);
                self.slot_store(&slot, &arg, "");
            }
        }
        match body {
            LamBodyRef::Block(b) => {
                for s in &b.statements {
                    self.stmt(s)?;
                }
                if !self.terminated {
                    if lam.ret == Ty::Void {
                        self.term("ret void");
                    } else {
                        self.term(format!("ret {} zeroinitializer", lam.ret.ll_repr(lam.ret_repr)));
                    }
                }
            }
            LamBodyRef::Expr(e) => {
                if lam.ret == Ty::Void {
                    self.expr(e)?;
                    self.term("ret void");
                } else {
                    let v = self.as_repr(e, lam.ret_repr)?;
                    self.term(format!("ret {} {}", lam.ret.ll_repr(lam.ret_repr), v.v));
                }
            }
        }
        let header = format!(
            "define internal {} {}({})",
            lam.ret.ll_repr(lam.ret_repr),
            lam.ll_name,
            decls.join(", ")
        );
        self.close_fn(header, saved_out);
        let emitted = std::mem::take(&mut self.out);
        self.restore_fn(st);
        self.aux.push_str(&emitted);

        // --- build the environment and the closure record in the caller
        let env = self.t();
        self.emit(format!("{env} = call ptr @ts_alloc(i64 {env_size})"));
        for (i, slot) in outer.iter().enumerate() {
            let v = if slot.boxed {
                self.load(&slot.ptr.clone(), "ptr")
            } else {
                self.slot_load(slot)
            };
            let ll = if slot.boxed { "ptr" } else { slot.ty.ll_repr(slot.repr) };
            let p = self.t();
            self.emit(format!(
                "{p} = getelementptr inbounds {env_name}, ptr {env}, i32 0, i32 {i}"
            ));
            self.emit(format!("store {ll} {v}, ptr {p}"));
        }
        let clo = self.t();
        self.emit(format!("{clo} = call ptr @ts_alloc(i64 16)"));
        self.emit(format!("store ptr {}, ptr {clo}", lam.ll_name));
        let pe = self.t();
        self.emit(format!("{pe} = getelementptr inbounds %TsClosure, ptr {clo}, i32 0, i32 1"));
        self.emit(format!("store ptr {env}, ptr {pe}"));

        let ty = Ty::Fn(Box::new(crate::ty::FnTy {
            params: lam.params.clone(),
            ret: lam.ret.clone(),
        }));
        Ok(Val { v: clo, ty, repr: Repr::F64 })
    }

    /// Wraps a top-level function so it can be used as a first-class value.
    /// The thunk exists because a closure's ABI takes an environment pointer
    /// and passes every `number` as `double`, while a named function may have
    /// integer-typed parameters.
    fn fn_thunk(&mut self, name: &str) -> String {
        if let Some(t) = self.thunks.get(name) {
            return t.clone();
        }
        let sig = self.a.fns[name].clone();
        let thunk = format!("@ts.{name}.thunk");
        let mut decls = vec!["ptr %env".to_string()];
        let mut args = Vec::new();
        let mut pre = String::new();
        let mut n = 0u32;
        for (i, (ty, r)) in sig.params.iter().zip(&sig.param_repr).enumerate() {
            let outer_ll = if ty.is_num() { "double" } else { ty.ll() };
            decls.push(format!("{outer_ll} %p{i}"));
            if ty.is_num() && *r == Repr::Int {
                n += 1;
                let _ = writeln!(pre, "  %c{n} = fptosi double %p{i} to i64");
                args.push(format!("i64 %c{n}"));
            } else {
                args.push(format!("{outer_ll} %p{i}"));
            }
        }
        let ret_outer = if sig.ret.is_num() { "double" } else { sig.ret.ll() };
        let mut b = String::new();
        let _ = writeln!(
            b,
            "define internal {ret_outer} {thunk}({}) #0 {{\nentry:",
            decls.join(", ")
        );
        b.push_str(&pre);
        if sig.ret == Ty::Void {
            let _ = writeln!(b, "  call void @ts.{name}({})", args.join(", "));
            let _ = writeln!(b, "  ret void");
        } else {
            let _ = writeln!(
                b,
                "  %r = call {} @ts.{name}({})",
                sig.ret.ll_repr(sig.ret_repr),
                args.join(", ")
            );
            if sig.ret.is_num() && sig.ret_repr == Repr::Int {
                let _ = writeln!(b, "  %rf = sitofp i64 %r to double\n  ret double %rf");
            } else {
                let _ = writeln!(b, "  ret {ret_outer} %r");
            }
        }
        let _ = writeln!(b, "}}\n");
        self.aux.push_str(&b);
        self.thunks.insert(name.to_string(), thunk.clone());
        thunk
    }

    fn closure_of_fn(&mut self, name: &str) -> R<Val> {
        let sig = self.a.fns[name].clone();
        let thunk = self.fn_thunk(name);
        let clo = self.t();
        self.emit(format!("{clo} = call ptr @ts_alloc(i64 16)"));
        self.emit(format!("store ptr {thunk}, ptr {clo}"));
        let pe = self.t();
        self.emit(format!("{pe} = getelementptr inbounds %TsClosure, ptr {clo}, i32 0, i32 1"));
        self.emit(format!("store ptr null, ptr {pe}"));
        Ok(Val {
            v: clo,
            ty: Ty::Fn(Box::new(crate::ty::FnTy { params: sig.params, ret: sig.ret })),
            repr: Repr::F64,
        })
    }

    /// Indirect call through a closure value.
    fn call_closure(&mut self, f: &Val, args: Vec<String>, ret: &Ty) -> R<Val> {
        let code = self.load(&f.v.clone(), "ptr");
        let pe = self.t();
        self.emit(format!("{pe} = getelementptr inbounds %TsClosure, ptr {}, i32 0, i32 1", f.v));
        let env = self.load(&pe, "ptr");
        let mut all = vec![format!("ptr {env}")];
        all.extend(args);
        if *ret == Ty::Void {
            self.emit(format!("call void {code}({})", all.join(", ")));
            Ok(Val { v: String::new(), ty: Ty::Void, repr: Repr::F64 })
        } else {
            let ll = if ret.is_num() { "double" } else { ret.ll() };
            let t = self.t();
            self.emit(format!("{t} = call {ll} {code}({})", all.join(", ")));
            Ok(Val { v: t, ty: ret.clone(), repr: Repr::F64 })
        }
    }
}

pub enum LamBodyRef<'x> {
    Block(&'x FunctionBody<'x>),
    Expr(&'x Expression<'x>),
}

// ------------------------------------------------------------ exceptions

impl<'a> Lower<'a> {
    /// Leaving a `try` block by any route other than falling off the end has
    /// to unwind the handler stack by hand.
    fn pop_handlers(&mut self, n: u32) {
        for _ in 0..n {
            self.emit("call void @ts_handler_pop()");
        }
    }

    /// Emits the enclosing `finally` bodies from innermost out to `down_to`.
    /// They are emitted inline at every exit rather than through an unwinder,
    /// which is why the body may appear more than once.
    fn run_finallys(&mut self, down_to: usize) -> R<()> {
        while self.finallys.len() > down_to {
            let b = self.finallys.pop().unwrap();
            for s in &b.body {
                self.stmt(s)?;
            }
            self.pending_finallys.push(b);
        }
        while let Some(b) = self.pending_finallys.pop() {
            self.finallys.push(b);
        }
        Ok(())
    }

    fn gen_try(&mut self, t: &'a TryStatement<'a>) -> R<()> {
        let body_l = self.label("try.body");
        let catch_l = self.label("try.catch");
        let end_l = self.label("try.end");
        let has_finally = t.finalizer.is_some();

        let jb = self.t();
        self.emit(format!("{jb} = call ptr @ts_handler_push()"));
        let r = self.t();
        self.emit(format!("{r} = call i32 @_setjmp(ptr {jb})"));
        let c = self.t();
        self.emit(format!("{c} = icmp eq i32 {r}, 0"));
        self.term(format!("br i1 {c}, label %{body_l}, label %{catch_l}"));

        if let Some(f) = &t.finalizer {
            self.finallys.push(f);
        }
        self.place(&body_l);
        self.try_depth += 1;
        for s in &t.block.body {
            self.stmt(s)?;
        }
        self.try_depth -= 1;
        if !self.terminated {
            self.emit("call void @ts_handler_pop()");
        }
        let body_open = !self.terminated;
        // Normal completion runs the finally on the way out.
        if body_open && has_finally {
            self.finallys.pop();
            let f = t.finalizer.as_ref().unwrap();
            for s in &f.body {
                self.stmt(s)?;
            }
            self.finallys.push(f);
        }
        self.term(format!("br label %{end_l}"));

        self.place(&catch_l);
        let mut catch_open = true;
        let mut rethrows = false;
        if let Some(h) = &t.handler {
            // A `throw` from the catch body still has to run the finally, so
            // the catch body gets its own handler when one is present.
            let inner_jb;
            let after_l = self.label("catch.after");
            let rethrow_l = self.label("catch.rethrow");
            if has_finally {
                inner_jb = self.t();
                self.emit(format!("{inner_jb} = call ptr @ts_handler_push()"));
                let ir = self.t();
                self.emit(format!("{ir} = call i32 @_setjmp(ptr {inner_jb})"));
                let ic = self.t();
                self.emit(format!("{ic} = icmp eq i32 {ir}, 0"));
                let run_l = self.label("catch.run");
                self.term(format!("br i1 {ic}, label %{run_l}, label %{rethrow_l}"));
                self.place(&run_l);
                self.try_depth += 1;
            }
            if let Some(param) = &h.param {
                if let BindingPattern::BindingIdentifier(id) = &param.pattern {
                    if let Some(sym) = id.symbol_id.get() {
                        let ty = self.a.var_ty.get(&sym).cloned().unwrap_or(Ty::Str);
                        let exc = self.t();
                        self.emit(format!("{exc} = call ptr @ts_current_exc()"));
                        let slot = self.declare_local(sym, id.name.as_str(), ty, Repr::F64);
                        self.slot_store(&slot, &exc, "");
                    }
                }
            }
            for s in &h.body.body {
                self.stmt(s)?;
            }
            if has_finally {
                self.try_depth -= 1;
                if !self.terminated {
                    self.emit("call void @ts_handler_pop()");
                }
                catch_open = !self.terminated;
                if catch_open {
                    self.term(format!("br label %{after_l}"));
                }
                // Rethrow path: run the finally, then propagate.
                self.place(&rethrow_l);
                let exc = self.t();
                self.emit(format!("{exc} = call ptr @ts_current_exc()"));
                self.finallys.pop();
                let f = t.finalizer.as_ref().unwrap();
                for s in &f.body {
                    self.stmt(s)?;
                }
                self.finallys.push(f);
                self.emit(format!("call void @ts_throw(ptr {exc})"));
                self.term("unreachable");
                rethrows = true;
                if catch_open {
                    self.place(&after_l);
                    self.finallys.pop();
                    for s in &f.body {
                        self.stmt(s)?;
                    }
                    self.finallys.push(f);
                } else {
                    self.terminated = true;
                }
            } else {
                catch_open = !self.terminated;
            }
        } else if has_finally {
            // `try`/`finally` with no catch: run the finally, then rethrow.
            let exc = self.t();
            self.emit(format!("{exc} = call ptr @ts_current_exc()"));
            self.finallys.pop();
            let f = t.finalizer.as_ref().unwrap();
            for s in &f.body {
                self.stmt(s)?;
            }
            self.finallys.push(f);
            self.emit(format!("call void @ts_throw(ptr {exc})"));
            self.term("unreachable");
            catch_open = false;
            rethrows = true;
        }
        let _ = rethrows;
        if has_finally {
            self.finallys.pop();
        }
        self.term(format!("br label %{end_l}"));
        if body_open || catch_open {
            self.place(&end_l);
        } else {
            self.terminated = true;
        }
        Ok(())
    }

    /// `Error` is not written in TypeScript anywhere, so its constructor is
    /// emitted directly.
    fn gen_builtin_error(&mut self) {
        self.out.push_str(
            "define void @ts.Error.ctor(ptr %arg.this, ptr %m) #0 {\nentry:\n  \
             store ptr %m, ptr %arg.this\n  ret void\n}\n\n",
        );
    }
}

// ------------------------------------------------------- library methods

#[derive(Clone, Copy, PartialEq)]
enum Iter {
    Map,
    Filter,
    ForEach,
    Reduce,
    Find,
    FindIndex,
    Some,
    Every,
}

impl<'a> Lower<'a> {
    fn args_of(&mut self, c: &'a CallExpression<'a>, want: &[Ty]) -> R<Vec<Val>> {
        let mut out = Vec::new();
        for (arg, w) in c.arguments.iter().zip(want) {
            let Some(e) = arg.as_expression() else {
                return err(c.span, "spread arguments are not supported");
            };
            let r = if w.is_num() { Repr::F64 } else { Repr::F64 };
            out.push(self.expr_as_ty(e, w, r)?);
        }
        Ok(out)
    }

    fn call_rt(&mut self, name: &str, args: &[String], ret_ll: &str) -> String {
        let t = self.t();
        if ret_ll == "void" {
            self.emit(format!("call void @{name}({})", args.join(", ")));
            return String::new();
        }
        self.emit(format!("{t} = call {ret_ll} @{name}({})", args.join(", ")));
        t
    }

    fn i32_to_bool(&mut self, v: &str) -> Val {
        let b = self.t();
        self.emit(format!("{b} = icmp ne i32 {v}, 0"));
        Val { v: b, ty: Ty::Bool, repr: Repr::F64 }
    }

    fn gen_string_method(
        &mut self,
        obj: &Val,
        prop: &str,
        c: &'a CallExpression<'a>,
        sg: &crate::builtins::Sig,
    ) -> R<Val> {
        let a = self.args_of(c, &sg.params)?;
        let s = format!("ptr {}", obj.v);
        let num = |v: &Val| format!("double {}", v.v);
        let str_ = |v: &Val| format!("ptr {}", v.v);
        let got = a.len();
        Ok(match prop {
            "toUpperCase" => Val { v: self.call_rt("ts_str_upper", &[s], "ptr"), ty: Ty::Str, repr: Repr::F64 },
            "toLowerCase" => Val { v: self.call_rt("ts_str_lower", &[s], "ptr"), ty: Ty::Str, repr: Repr::F64 },
            "trim" | "trimStart" | "trimEnd" => {
                let (st, en) = match prop {
                    "trimStart" => (1, 0),
                    "trimEnd" => (0, 1),
                    _ => (1, 1),
                };
                let v = self.call_rt("ts_str_trim", &[s, format!("i32 {st}"), format!("i32 {en}")], "ptr");
                Val { v, ty: Ty::Str, repr: Repr::F64 }
            }
            "slice" | "substring" => {
                let f = if prop == "slice" { "ts_str_slice" } else { "ts_str_substring" };
                let b = if got > 1 { num(&a[1]) } else { "double 0.0".into() };
                let v = self.call_rt(f, &[s, num(&a[0]), b, format!("i32 {}", (got > 1) as i32)], "ptr");
                Val { v, ty: Ty::Str, repr: Repr::F64 }
            }
            "indexOf" => {
                let from = if got > 1 { num(&a[1]) } else { "double 0.0".into() };
                let v = self.call_rt("ts_str_index_of", &[s, str_(&a[0]), from], "double");
                Val { v, ty: Ty::Num, repr: Repr::F64 }
            }
            "lastIndexOf" => Val {
                v: self.call_rt("ts_str_last_index_of", &[s, str_(&a[0])], "double"),
                ty: Ty::Num,
                repr: Repr::F64,
            },
            "includes" | "startsWith" | "endsWith" => {
                let f = match prop {
                    "includes" => "ts_str_includes",
                    "startsWith" => "ts_str_starts_with",
                    _ => "ts_str_ends_with",
                };
                let v = self.call_rt(f, &[s, str_(&a[0])], "i32");
                self.i32_to_bool(&v)
            }
            "split" => {
                let v = self.call_rt("ts_str_split", &[s, str_(&a[0])], "ptr");
                Val { v, ty: Ty::Array(Box::new(Ty::Str)), repr: Repr::F64 }
            }
            "repeat" => Val {
                v: self.call_rt("ts_str_repeat", &[s, num(&a[0])], "ptr"),
                ty: Ty::Str,
                repr: Repr::F64,
            },
            "padStart" | "padEnd" => {
                let pad = if got > 1 {
                    str_(&a[1])
                } else {
                    let g = self.intern(" ");
                    format!("ptr {g}")
                };
                let at_start = (prop == "padStart") as i32;
                let v = self.call_rt("ts_str_pad", &[s, num(&a[0]), pad, format!("i32 {at_start}")], "ptr");
                Val { v, ty: Ty::Str, repr: Repr::F64 }
            }
            "replace" | "replaceAll" => {
                let all = (prop == "replaceAll") as i32;
                let v = self.call_rt(
                    "ts_str_replace",
                    &[s, str_(&a[0]), str_(&a[1]), format!("i32 {all}")],
                    "ptr",
                );
                Val { v, ty: Ty::Str, repr: Repr::F64 }
            }
            "concat" => {
                let v = self.concat(&obj.v.clone(), &a[0].v.clone());
                Val { v, ty: Ty::Str, repr: Repr::F64 }
            }
            "charAt" | "at" => Val {
                v: self.call_rt("ts_str_char_at", &[s, num(&a[0])], "ptr"),
                ty: Ty::Str,
                repr: Repr::F64,
            },
            "charCodeAt" | "codePointAt" => Val {
                v: self.call_rt("ts_str_char_code_at", &[s, num(&a[0])], "double"),
                ty: Ty::Num,
                repr: Repr::F64,
            },
            "localeCompare" => {
                let v = self.call_rt("ts_str_cmp", &[s, str_(&a[0])], "i32");
                let d = self.t();
                self.emit(format!("{d} = sitofp i32 {v} to double"));
                Val { v: d, ty: Ty::Num, repr: Repr::F64 }
            }
            _ => return err(c.span, format!("`String.{prop}` is not implemented")),
        })
    }

    fn gen_array_method(
        &mut self,
        obj: &Val,
        elem: &Ty,
        prop: &str,
        c: &'a CallExpression<'a>,
        sg: &crate::builtins::Sig,
    ) -> R<Val> {
        let er = elem_repr_of(elem);
        let ell = elem.ll_repr(er);
        let (esize, _) = elem.layout(er);
        let kind = crate::builtins::elem_kind(elem, er == Repr::Int);
        let arr = format!("ptr {}", obj.v);
        match prop {
            "forEach" | "filter" | "some" | "every" | "findIndex" => {
                let op = match prop {
                    "forEach" => Iter::ForEach,
                    "filter" => Iter::Filter,
                    "some" => Iter::Some,
                    "every" => Iter::Every,
                    _ => Iter::FindIndex,
                };
                let cb = self.expr(c.arguments[0].as_expression().unwrap())?;
                return self.gen_iter(obj, elem, &cb, op, None, elem.clone());
            }
            "sort" => {
                let cb = match c.arguments.first().and_then(|a| a.as_expression()) {
                    Some(e) => self.expr(e)?.v,
                    None => "null".into(),
                };
                self.emit(format!(
                    "call void @ts_array_sort(ptr {}, ptr {cb}, i32 {kind})",
                    obj.v
                ));
                return Ok(obj.clone());
            }
            _ => {}
        }
        let a = self.args_of(c, &sg.params)?;
        let got = a.len();
        Ok(match prop {
            "push" => {
                let slot = self.call_rt("ts_array_push_slot", &[arr], "ptr");
                let tag = self.elem_tbaa(elem, er);
                self.emit(format!("store {ell} {}, ptr {slot}{tag}", a[0].v));
                let n = self.array_len(&obj.v.clone());
                Val { v: n, ty: Ty::Num, repr: Repr::Int }
            }
            "pop" | "shift" => {
                // JavaScript yields `undefined` from an empty array rather
                // than failing, and the TypeScript lib types it that way.
                let f = if prop == "pop" { "ts_array_pop_slot" } else { "ts_array_shift_slot" };
                let len = self.array_len(&obj.v.clone());
                let some = self.label("pop.some");
                let none = self.label("pop.none");
                let done = self.label("pop.done");
                let empty = self.t();
                self.emit(format!("{empty} = icmp eq i64 {len}, 0"));
                self.term(format!("br i1 {empty}, label %{none}, label %{some}"));
                self.place(&some);
                let slot = self.call_rt(f, &[arr], "ptr");
                let raw = self.load(&slot, ell);
                let boxed = if elem.is_ptr() {
                    raw
                } else {
                    let b = self.t();
                    self.emit(format!("{b} = call ptr @ts_alloc(i64 8)"));
                    self.emit(format!("store {ell} {raw}, ptr {b}"));
                    b
                };
                let sb = self.blk.clone();
                self.term(format!("br label %{done}"));
                self.place(&none);
                let nb = self.blk.clone();
                self.term(format!("br label %{done}"));
                self.place(&done);
                let phi = self.t();
                self.emit(format!("{phi} = phi ptr [ {boxed}, %{sb} ], [ null, %{nb} ]"));
                Val { v: phi, ty: elem.clone().opt(), repr: Repr::F64 }
            }
            "unshift" => {
                let slot = self.call_rt("ts_array_unshift_slot", &[arr], "ptr");
                self.emit(format!("store {ell} {}, ptr {slot}", a[0].v));
                let n = self.array_len(&obj.v.clone());
                Val { v: n, ty: Ty::Num, repr: Repr::Int }
            }
            "join" => {
                let sep = if got > 0 {
                    format!("ptr {}", a[0].v)
                } else {
                    let g = self.intern(",");
                    format!("ptr {g}")
                };
                let v = self.call_rt("ts_array_join", &[arr, sep, format!("i32 {kind}")], "ptr");
                Val { v, ty: Ty::Str, repr: Repr::F64 }
            }
            "slice" => {
                let from = if got > 0 { format!("double {}", a[0].v) } else { "double 0.0".into() };
                let to = if got > 1 { format!("double {}", a[1].v) } else { "double 0.0".into() };
                let v = self.call_rt(
                    "ts_array_slice",
                    &[arr, from, to, format!("i32 {}", (got > 1) as i32)],
                    "ptr",
                );
                Val { v, ty: Ty::Array(Box::new(elem.clone())), repr: Repr::F64 }
            }
            "concat" => {
                let v = self.call_rt("ts_array_concat", &[arr, format!("ptr {}", a[0].v)], "ptr");
                Val { v, ty: Ty::Array(Box::new(elem.clone())), repr: Repr::F64 }
            }
            "reverse" => {
                self.emit(format!("call void @ts_array_reverse(ptr {})", obj.v));
                obj.clone()
            }
            "fill" => {
                let out = self.gen_fill(obj, elem, &a[0])?;
                out
            }
            "indexOf" | "lastIndexOf" | "includes" => {
                self.gen_index_of(obj, elem, &a[0], prop, esize)?
            }
            _ => return err(c.span, format!("`Array.{prop}` is not implemented")),
        })
    }
}

impl<'a> Lower<'a> {
    fn cb_arg(&mut self, v: &str, ty: &Ty, repr: Repr) -> String {
        // The closure ABI passes every `number` as a double.
        if ty.is_num() && repr == Repr::Int {
            let d = self.t();
            self.emit(format!("{d} = sitofp i64 {v} to double"));
            format!("double {d}")
        } else if ty.is_num() {
            format!("double {v}")
        } else {
            format!("{} {v}", ty.ll())
        }
    }

    /// One inline loop shape serves `map`, `filter`, `forEach`, `reduce`,
    /// `find`, `findIndex`, `some` and `every`. Emitting the loop here rather
    /// than in the runtime keeps the callback a direct call that LLVM can
    /// often inline away entirely.
    fn gen_iter(
        &mut self,
        arr: &Val,
        elem: &Ty,
        cb: &Val,
        op: Iter,
        init: Option<Val>,
        _out: Ty,
    ) -> R<Val> {
        let Ty::Fn(ft) = cb.ty.inner().clone() else {
            return err(Span::default(), "expected a function");
        };
        let er = elem_repr_of(elem);
        let ell = elem.ll_repr(er);
        let cb_ret = ft.ret.clone();
        let cb_ret_ll = if cb_ret.is_num() { "double" } else { cb_ret.ll() };

        let len = self.array_len(&arr.v.clone());
        let data = self.array_data(&arr.v.clone());

        // Result storage, chosen per operation.
        let (out_arr, acc_slot, out_elem) = match op {
            Iter::Map => {
                let (osz, _) = cb_ret.layout(Repr::F64);
                let o = self.t();
                self.emit(format!("{o} = call ptr @ts_array_new(i64 {osz}, i64 {len}, ptr null)"));
                (Some(o), None, cb_ret.clone())
            }
            Iter::Filter => {
                let (esz, _) = elem.layout(er);
                let o = self.t();
                self.emit(format!("{o} = call ptr @ts_array_new(i64 {esz}, i64 0, ptr null)"));
                (Some(o), None, elem.clone())
            }
            Iter::Reduce => {
                let init = init.unwrap();
                let slot = self.alloca("acc", if init.ty.is_num() { "double" } else { init.ty.ll() });
                let iv = self.coerce(init.clone(), Repr::F64);
                self.emit(format!(
                    "store {} {}, ptr {slot}",
                    if init.ty.is_num() { "double" } else { init.ty.ll() },
                    iv.v
                ));
                (None, Some((slot, init.ty)), Ty::Void)
            }
            Iter::Some | Iter::Every => {
                let slot = self.alloca("res", "i1");
                let start = if op == Iter::Every { "true" } else { "false" };
                self.emit(format!("store i1 {start}, ptr {slot}"));
                (None, Some((slot, Ty::Bool)), Ty::Void)
            }
            Iter::FindIndex => {
                let slot = self.alloca("res", "double");
                self.emit(format!("store double -1.0, ptr {slot}"));
                (None, Some((slot, Ty::Num)), Ty::Void)
            }
            Iter::Find => {
                let slot = self.alloca("res", "ptr");
                self.emit(format!("store ptr null, ptr {slot}"));
                (None, Some((slot, elem.clone().opt())), Ty::Void)
            }
            Iter::ForEach => (None, None, Ty::Void),
        };

        let out_len = self.alloca("outn", "i64");
        self.emit(format!("store i64 0, ptr {out_len}"));
        let i_slot = self.alloca("i", "i64");
        self.emit(format!("store i64 0, ptr {i_slot}"));
        let head = self.label("it.head");
        let body = self.label("it.body");
        let step = self.label("it.step");
        let end = self.label("it.end");
        self.term(format!("br label %{head}"));
        self.place(&head);
        let i = self.load(&i_slot, "i64");
        let c = self.t();
        self.emit(format!("{c} = icmp ult i64 {i}, {len}"));
        self.term(format!("br i1 {c}, label %{body}, label %{end}"));

        self.place(&body);
        let p = self.t();
        self.emit(format!("{p} = getelementptr inbounds {ell}, ptr {data}, i64 {i}"));
        let tag = self.elem_tbaa(elem, er);
        let v = self.t();
        self.emit(format!("{v} = load {ell}, ptr {p}{tag}"));
        let idx = self.t();
        self.emit(format!("{idx} = sitofp i64 {i} to double"));

        let mut args = Vec::new();
        if op == Iter::Reduce {
            let (slot, aty) = acc_slot.clone().unwrap();
            let all = if aty.is_num() { "double" } else { aty.ll() };
            let a = self.load(&slot, all);
            args.push(format!("{all} {a}"));
        }
        let ea = self.cb_arg(&v, elem, er);
        args.push(ea);
        args.push(format!("double {idx}"));
        let r = self.call_closure(cb, args, &cb_ret)?;

        match op {
            Iter::Map => {
                let o = out_arr.clone().unwrap();
                let od = self.array_data(&o);
                let op2 = self.t();
                self.emit(format!("{op2} = getelementptr inbounds {cb_ret_ll}, ptr {od}, i64 {i}"));
                self.emit(format!("store {cb_ret_ll} {}, ptr {op2}", r.v));
                self.term(format!("br label %{step}"));
            }
            Iter::Filter => {
                let keep = self.label("it.keep");
                self.term(format!("br i1 {}, label %{keep}, label %{step}", r.v));
                self.place(&keep);
                let o = out_arr.clone().unwrap();
                let slot = self.t();
                self.emit(format!("{slot} = call ptr @ts_array_push_slot(ptr {o})"));
                self.emit(format!("store {ell} {v}, ptr {slot}"));
                self.term(format!("br label %{step}"));
            }
            Iter::ForEach => self.term(format!("br label %{step}")),
            Iter::Reduce => {
                let (slot, aty) = acc_slot.clone().unwrap();
                let all = if aty.is_num() { "double" } else { aty.ll() };
                self.emit(format!("store {all} {}, ptr {slot}", r.v));
                self.term(format!("br label %{step}"));
            }
            Iter::Some => {
                let hit = self.label("it.hit");
                self.term(format!("br i1 {}, label %{hit}, label %{step}", r.v));
                self.place(&hit);
                let (slot, _) = acc_slot.clone().unwrap();
                self.emit(format!("store i1 true, ptr {slot}"));
                self.term(format!("br label %{end}"));
            }
            Iter::Every => {
                let miss = self.label("it.miss");
                self.term(format!("br i1 {}, label %{step}, label %{miss}", r.v));
                self.place(&miss);
                let (slot, _) = acc_slot.clone().unwrap();
                self.emit(format!("store i1 false, ptr {slot}"));
                self.term(format!("br label %{end}"));
            }
            Iter::FindIndex => {
                let hit = self.label("it.hit");
                self.term(format!("br i1 {}, label %{hit}, label %{step}", r.v));
                self.place(&hit);
                let (slot, _) = acc_slot.clone().unwrap();
                self.emit(format!("store double {idx}, ptr {slot}"));
                self.term(format!("br label %{end}"));
            }
            Iter::Find => {
                let hit = self.label("it.hit");
                self.term(format!("br i1 {}, label %{hit}, label %{step}", r.v));
                self.place(&hit);
                let (slot, _) = acc_slot.clone().unwrap();
                let boxed = if elem.is_ptr() {
                    v.clone()
                } else {
                    let b = self.t();
                    self.emit(format!("{b} = call ptr @ts_alloc(i64 8)"));
                    self.emit(format!("store {ell} {v}, ptr {b}"));
                    b
                };
                self.emit(format!("store ptr {boxed}, ptr {slot}"));
                self.term(format!("br label %{end}"));
            }
        }

        self.place(&step);
        let i2 = self.load(&i_slot, "i64");
        let inc = self.t();
        self.emit(format!("{inc} = add nuw nsw i64 {i2}, 1"));
        self.emit(format!("store i64 {inc}, ptr {i_slot}"));
        self.term(format!("br label %{head}"));
        self.place(&end);
        let _ = out_len;

        Ok(match op {
            Iter::Map => Val {
                v: out_arr.unwrap(),
                ty: Ty::Array(Box::new(out_elem)),
                repr: Repr::F64,
            },
            Iter::Filter => Val {
                v: out_arr.unwrap(),
                ty: Ty::Array(Box::new(elem.clone())),
                repr: Repr::F64,
            },
            Iter::ForEach => Val { v: String::new(), ty: Ty::Void, repr: Repr::F64 },
            Iter::Reduce => {
                let (slot, aty) = acc_slot.unwrap();
                let all = if aty.is_num() { "double" } else { aty.ll() };
                let v = self.load(&slot, all);
                Val { v, ty: aty, repr: Repr::F64 }
            }
            Iter::Some | Iter::Every => {
                let (slot, _) = acc_slot.unwrap();
                let v = self.load(&slot, "i1");
                Val { v, ty: Ty::Bool, repr: Repr::F64 }
            }
            Iter::FindIndex => {
                let (slot, _) = acc_slot.unwrap();
                let v = self.load(&slot, "double");
                Val { v, ty: Ty::Num, repr: Repr::F64 }
            }
            Iter::Find => {
                let (slot, ty) = acc_slot.unwrap();
                let v = self.load(&slot, "ptr");
                Val { v, ty, repr: Repr::F64 }
            }
        })
    }

    fn gen_fill(&mut self, arr: &Val, elem: &Ty, v: &Val) -> R<Val> {
        let er = elem_repr_of(elem);
        let ell = elem.ll_repr(er);
        let len = self.array_len(&arr.v.clone());
        let data = self.array_data(&arr.v.clone());
        let i_slot = self.alloca("i", "i64");
        self.emit(format!("store i64 0, ptr {i_slot}"));
        let head = self.label("fill.head");
        let body = self.label("fill.body");
        let end = self.label("fill.end");
        self.term(format!("br label %{head}"));
        self.place(&head);
        let i = self.load(&i_slot, "i64");
        let c = self.t();
        self.emit(format!("{c} = icmp ult i64 {i}, {len}"));
        self.term(format!("br i1 {c}, label %{body}, label %{end}"));
        self.place(&body);
        let p = self.t();
        self.emit(format!("{p} = getelementptr inbounds {ell}, ptr {data}, i64 {i}"));
        self.emit(format!("store {ell} {}, ptr {p}", v.v));
        let inc = self.t();
        self.emit(format!("{inc} = add nuw nsw i64 {i}, 1"));
        self.emit(format!("store i64 {inc}, ptr {i_slot}"));
        self.term(format!("br label %{head}"));
        self.place(&end);
        Ok(arr.clone())
    }

    fn gen_index_of(
        &mut self,
        arr: &Val,
        elem: &Ty,
        needle: &Val,
        prop: &str,
        _esize: u64,
    ) -> R<Val> {
        let er = elem_repr_of(elem);
        let ell = elem.ll_repr(er);
        let len = self.array_len(&arr.v.clone());
        let data = self.array_data(&arr.v.clone());
        let res = self.alloca("idx", "double");
        self.emit(format!("store double -1.0, ptr {res}"));
        let i_slot = self.alloca("i", "i64");
        let last = prop == "lastIndexOf";
        self.emit(format!("store i64 0, ptr {i_slot}"));
        let head = self.label("idx.head");
        let body = self.label("idx.body");
        let hit = self.label("idx.hit");
        let step = self.label("idx.step");
        let end = self.label("idx.end");
        self.term(format!("br label %{head}"));
        self.place(&head);
        let i = self.load(&i_slot, "i64");
        let c = self.t();
        self.emit(format!("{c} = icmp ult i64 {i}, {len}"));
        self.term(format!("br i1 {c}, label %{body}, label %{end}"));
        self.place(&body);
        let p = self.t();
        self.emit(format!("{p} = getelementptr inbounds {ell}, ptr {data}, i64 {i}"));
        let v = self.t();
        self.emit(format!("{v} = load {ell}, ptr {p}"));
        let eq = if *elem == Ty::Str {
            let r = self.t();
            self.emit(format!("{r} = call i32 @ts_str_eq(ptr {v}, ptr {})", needle.v));
            let b = self.t();
            self.emit(format!("{b} = icmp ne i32 {r}, 0"));
            b
        } else {
            let b = self.t();
            let op = if *elem == Ty::Num && er == Repr::F64 { "fcmp oeq" } else { "icmp eq" };
            self.emit(format!("{b} = {op} {ell} {v}, {}", needle.v));
            b
        };
        self.term(format!("br i1 {eq}, label %{hit}, label %{step}"));
        self.place(&hit);
        let idx = self.t();
        self.emit(format!("{idx} = sitofp i64 {i} to double"));
        self.emit(format!("store double {idx}, ptr {res}"));
        if last {
            self.term(format!("br label %{step}"));
        } else {
            self.term(format!("br label %{end}"));
        }
        self.place(&step);
        let i2 = self.load(&i_slot, "i64");
        let inc = self.t();
        self.emit(format!("{inc} = add nuw nsw i64 {i2}, 1"));
        self.emit(format!("store i64 {inc}, ptr {i_slot}"));
        self.term(format!("br label %{head}"));
        self.place(&end);
        let r = self.load(&res, "double");
        if prop == "includes" {
            let b = self.t();
            self.emit(format!("{b} = fcmp oge double {r}, 0.0"));
            return Ok(Val { v: b, ty: Ty::Bool, repr: Repr::F64 });
        }
        Ok(Val { v: r, ty: Ty::Num, repr: Repr::F64 })
    }
}

impl<'a> Lower<'a> {
    fn gen_global_fn(&mut self, name: &str, c: &'a CallExpression<'a>) -> R<Option<Val>> {
        let arg = |me: &mut Self, i: usize| -> R<Val> {
            let e = c.arguments[i].as_expression().unwrap();
            me.expr(e)
        };
        Ok(Some(match name {
            "parseInt" => {
                let s = arg(self, 0)?;
                let radix = if c.arguments.len() > 1 {
                    let r = arg(self, 1)?;
                    self.coerce(r, Repr::F64).v
                } else {
                    "0.0".into()
                };
                let v = self.call_rt(
                    "ts_parse_int",
                    &[format!("ptr {}", s.v), format!("double {radix}")],
                    "double",
                );
                Val { v, ty: Ty::Num, repr: Repr::F64 }
            }
            "parseFloat" => {
                let s = arg(self, 0)?;
                let v = self.call_rt("ts_parse_float", &[format!("ptr {}", s.v)], "double");
                Val { v, ty: Ty::Num, repr: Repr::F64 }
            }
            "Number" => {
                let s = arg(self, 0)?;
                let v = self.call_rt("ts_str_to_num", &[format!("ptr {}", s.v)], "double");
                Val { v, ty: Ty::Num, repr: Repr::F64 }
            }
            "String" => {
                let v = self.expr_at(c.arguments[0].as_expression().unwrap())?;
                let s = self.to_string_val(&v, c.span)?;
                Val { v: s, ty: Ty::Str, repr: Repr::F64 }
            }
            "isNaN" => {
                let n = arg(self, 0)?;
                let d = self.coerce(n, Repr::F64);
                let b = self.t();
                self.emit(format!("{b} = fcmp uno double {}, 0.0", d.v));
                Val { v: b, ty: Ty::Bool, repr: Repr::F64 }
            }
            "setTimeout" => {
                let cb = arg(self, 0)?;
                let ms = arg(self, 1)?;
                let ms = self.coerce(ms, Repr::F64);
                self.emit(format!(
                    "call void @ts_set_timeout(ptr {}, double {})",
                    cb.v, ms.v
                ));
                Val { v: String::new(), ty: Ty::Void, repr: Repr::F64 }
            }
            "queueMicrotask" => {
                let cb = arg(self, 0)?;
                self.emit(format!("call void @ts_set_timeout(ptr {}, double 0.0)", cb.v));
                Val { v: String::new(), ty: Ty::Void, repr: Repr::F64 }
            }
            "isFinite" => {
                let n = arg(self, 0)?;
                let d = self.coerce(n, Repr::F64);
                self.intrinsics.insert("fabs");
                let a = self.t();
                self.emit(format!("{a} = call double @llvm.fabs.f64(double {})", d.v));
                let b = self.t();
                self.emit(format!("{b} = fcmp olt double {a}, 0x7FF0000000000000"));
                Val { v: b, ty: Ty::Bool, repr: Repr::F64 }
            }
            _ => return Ok(None),
        }))
    }
}

impl<'a> Lower<'a> {
    fn gen_module_property(&mut self, module: &str, prop: &str, span: Span) -> R<Val> {
        Ok(match (module, prop) {
            ("process", "argv") => Val {
                v: self.call_rt("ts_argv", &[], "ptr"),
                ty: Ty::Array(Box::new(Ty::Str)),
                repr: Repr::F64,
            },
            ("process", "env") => Val {
                v: self.call_rt("ts_env", &[], "ptr"),
                ty: Ty::Map(Box::new(Ty::Str), Box::new(Ty::Str)),
                repr: Repr::F64,
            },
            ("process", "platform") => Val {
                v: self.call_rt("ts_platform", &[], "ptr"),
                ty: Ty::Str,
                repr: Repr::F64,
            },
            _ => return err(span, format!("`{module}.{prop}` is not supported")),
        })
    }

    fn gen_module_call(
        &mut self,
        module: &str,
        member: &str,
        c: &'a CallExpression<'a>,
    ) -> R<Val> {
        // `process.argv` and friends read as properties even when written as
        // an imported binding, so try that first.
        if crate::builtins::module_member(module, member).is_none() {
            return self.gen_module_property(module, member, c.span);
        }
        let sg = crate::builtins::module_member(module, member).unwrap();
        let a = self.args_of(c, &sg.params)?;
        let p = |i: usize| format!("ptr {}", a[i].v);
        Ok(match (module, member) {
            ("fs", "readFileSync") => Val {
                v: self.call_rt("ts_read_file", &[p(0)], "ptr"),
                ty: Ty::Str,
                repr: Repr::F64,
            },
            ("fs", "writeFileSync") | ("fs", "appendFileSync") => {
                let ap = (member == "appendFileSync") as i32;
                self.emit(format!(
                    "call void @ts_write_file({}, {}, i32 {ap})",
                    p(0),
                    p(1)
                ));
                Val { v: String::new(), ty: Ty::Void, repr: Repr::F64 }
            }
            ("fs", "existsSync") => {
                let r = self.call_rt("ts_exists", &[p(0)], "i32");
                self.i32_to_bool(&r)
            }
            ("fs", "readdirSync") => Val {
                v: self.call_rt("ts_readdir", &[p(0)], "ptr"),
                ty: Ty::Array(Box::new(Ty::Str)),
                repr: Repr::F64,
            },
            ("fs", "mkdirSync") => {
                self.emit(format!("call void @ts_mkdir({}, i32 1)", p(0)));
                Val { v: String::new(), ty: Ty::Void, repr: Repr::F64 }
            }
            ("fs", "unlinkSync") | ("fs", "rmSync") => {
                self.emit(format!("call void @ts_unlink({})", p(0)));
                Val { v: String::new(), ty: Ty::Void, repr: Repr::F64 }
            }
            ("path", "join") | ("path", "resolve") => {
                // Collect the parts into an array so one runtime helper covers
                // every arity.
                let arr = self.t();
                self.emit(format!("{arr} = call ptr @ts_array_new(i64 8, i64 0, ptr null)"));
                for v in &a {
                    let slot = self.t();
                    self.emit(format!("{slot} = call ptr @ts_array_push_slot(ptr {arr})"));
                    self.emit(format!("store ptr {}, ptr {slot}", v.v));
                }
                Val {
                    v: self.call_rt("ts_path_join", &[format!("ptr {arr}")], "ptr"),
                    ty: Ty::Str,
                    repr: Repr::F64,
                }
            }
            ("path", "basename") => Val {
                v: self.call_rt("ts_basename", &[p(0)], "ptr"),
                ty: Ty::Str,
                repr: Repr::F64,
            },
            ("path", "dirname") => Val {
                v: self.call_rt("ts_dirname", &[p(0)], "ptr"),
                ty: Ty::Str,
                repr: Repr::F64,
            },
            ("path", "extname") => Val {
                v: self.call_rt("ts_extname", &[p(0)], "ptr"),
                ty: Ty::Str,
                repr: Repr::F64,
            },
            ("os", "platform") => Val {
                v: self.call_rt("ts_platform", &[], "ptr"),
                ty: Ty::Str,
                repr: Repr::F64,
            },
            ("process", "cwd") => Val {
                v: self.call_rt("ts_cwd", &[], "ptr"),
                ty: Ty::Str,
                repr: Repr::F64,
            },
            ("process", "exit") => {
                let code = a.first().map(|v| v.v.clone()).unwrap_or_else(|| "0.0".into());
                self.emit(format!("call void @ts_exit(double {code})"));
                self.term("unreachable");
                Val { v: String::new(), ty: Ty::Never, repr: Repr::F64 }
            }
            _ => return err(c.span, format!("`{module}.{member}` is not implemented")),
        })
    }
}

impl<'a> Lower<'a> {
    fn gen_promise_static(&mut self, prop: &str, c: &'a CallExpression<'a>) -> R<Val> {
        let ty = self.a.ty.get(&c.node_id()).cloned().unwrap_or(Ty::Void);
        match prop {
            "all" => {
                let arr = self.expr(c.arguments[0].as_expression().unwrap())?;
                let v = self.call_rt("ts_promise_all", &[format!("ptr {}", arr.v)], "ptr");
                Ok(Val { v, ty, repr: Repr::F64 })
            }
            "resolve" => {
                let val = match c.arguments.first().and_then(|a| a.as_expression()) {
                    Some(e) => self.expr_at(e)?,
                    None => Val { v: "0".into(), ty: Ty::Num, repr: Repr::Int },
                };
                // A promise carries its value as raw bits and reads them back
                // as a double, so an integer widens before it is packed.
                let val = self.coerce(val, Repr::F64);
                let bits = self.to_bits(&val);
                let v = self.call_rt("ts_promise_resolved", &[format!("i64 {bits}")], "ptr");
                Ok(Val { v, ty, repr: Repr::F64 })
            }
            _ => err(c.span, format!("`Promise.{prop}` is not implemented")),
        }
    }
}

impl<'a> Lower<'a> {
    /// Materialises anything iterable into a fresh array.
    fn to_array(&mut self, v: &Val, span: Span) -> R<Val> {
        Ok(match v.ty.inner().clone() {
            Ty::Array(e) => {
                let a = self.call_rt(
                    "ts_array_slice",
                    &[format!("ptr {}", v.v), "double 0.0".into(), "double 0.0".into(), "i32 0".into()],
                    "ptr",
                );
                Val { v: a, ty: Ty::Array(e), repr: Repr::F64 }
            }
            Ty::Iter(e) => {
                let a = self.call_rt("ts_iter_rest", &[format!("ptr {}", v.v)], "ptr");
                Val { v: a, ty: Ty::Array(e), repr: Repr::F64 }
            }
            Ty::Set(e) => {
                let a = self.call_rt("ts_map_keys", &[format!("ptr {}", v.v)], "ptr");
                Val { v: a, ty: Ty::Array(e), repr: Repr::F64 }
            }
            Ty::Map(k, val) => self.gen_map_entries(v, &k, &val, span)?,
            Ty::Str => {
                let a = self.call_rt("ts_str_chars", &[format!("ptr {}", v.v)], "ptr");
                Val { v: a, ty: Ty::Array(Box::new(Ty::Str)), repr: Repr::F64 }
            }
            other => return err(span, format!("`{other}` is not iterable")),
        })
    }

    fn gen_iter_next(&mut self, it: &Val, elem: &Ty, shape_ty: &Ty) -> R<Val> {
        let Ty::Shape(si) = shape_ty.clone() else {
            return err(Span::default(), "iterator result needs an object type");
        };
        let sh = self.a.shapes[si as usize].clone();
        let er = elem_repr_of(elem);
        let ell = elem.ll_repr(er);
        let obj = self.t();
        self.emit(format!("{obj} = call ptr @ts_alloc(i64 {})", sh.size));
        let slot = self.call_rt("ts_iter_next_slot", &[format!("ptr {}", it.v)], "ptr");
        let done = self.t();
        self.emit(format!("{done} = icmp eq ptr {slot}, null"));

        let some = self.label("it.some");
        let fin = self.label("it.fin");
        let join = self.label("it.join");
        self.term(format!("br i1 {done}, label %{fin}, label %{some}"));
        self.place(&some);
        let raw = self.load(&slot, ell);
        let boxed = if elem.is_ptr() {
            raw
        } else {
            let b = self.t();
            self.emit(format!("{b} = call ptr @ts_alloc(i64 8)"));
            self.emit(format!("store {ell} {raw}, ptr {b}"));
            b
        };
        let sb = self.blk.clone();
        self.term(format!("br label %{join}"));
        self.place(&fin);
        let fb = self.blk.clone();
        self.term(format!("br label %{join}"));
        self.place(&join);
        let value = self.t();
        self.emit(format!("{value} = phi ptr [ {boxed}, %{sb} ], [ null, %{fb} ]"));

        for (idx, f) in sh.fields.iter().enumerate() {
            let p = self.t();
            self.emit(format!(
                "{p} = getelementptr inbounds %S.{si}, ptr {obj}, i32 0, i32 {idx}"
            ));
            if f.name == "done" {
                self.emit(format!("store i1 {done}, ptr {p}"));
            } else {
                self.emit(format!("store ptr {value}, ptr {p}"));
            }
        }
        Ok(Val { v: obj, ty: shape_ty.clone(), repr: Repr::F64 })
    }
}

impl<'a> Lower<'a> {
    fn gen_number_static(&mut self, prop: &str, c: &'a CallExpression<'a>) -> R<Val> {
        let a = self.expr_as_ty(c.arguments[0].as_expression().unwrap(), &Ty::Num, Repr::F64)?;
        Ok(match prop {
            "isNaN" => {
                let b = self.t();
                self.emit(format!("{b} = fcmp uno double {}, 0.0", a.v));
                Val { v: b, ty: Ty::Bool, repr: Repr::F64 }
            }
            "isFinite" => {
                self.intrinsics.insert("fabs");
                let m = self.t();
                self.emit(format!("{m} = call double @llvm.fabs.f64(double {})", a.v));
                let b = self.t();
                self.emit(format!("{b} = fcmp olt double {m}, 0x7FF0000000000000"));
                Val { v: b, ty: Ty::Bool, repr: Repr::F64 }
            }
            "isInteger" | "isSafeInteger" => {
                self.intrinsics.insert("trunc");
                self.intrinsics.insert("fabs");
                let t = self.t();
                self.emit(format!("{t} = call double @llvm.trunc.f64(double {})", a.v));
                let eq = self.t();
                self.emit(format!("{eq} = fcmp oeq double {t}, {}", a.v));
                let m = self.t();
                self.emit(format!("{m} = call double @llvm.fabs.f64(double {})", a.v));
                let lim = if prop == "isSafeInteger" {
                    fpconst(9007199254740991.0)
                } else {
                    fpconst(f64::INFINITY)
                };
                let fin = self.t();
                self.emit(format!("{fin} = fcmp ole double {m}, {lim}"));
                let b = self.t();
                self.emit(format!("{b} = and i1 {eq}, {fin}"));
                Val { v: b, ty: Ty::Bool, repr: Repr::F64 }
            }
            _ => return err(c.span, format!("`Number.{prop}` is not implemented")),
        })
    }
}

impl<'a> Lower<'a> {
    /// `Object.keys` and `Object.values` on a structural type: the key list is
    /// known at compile time, so both become plain array construction.
    fn gen_object_static(&mut self, prop: &str, c: &'a CallExpression<'a>) -> R<Val> {
        let arg = c.arguments[0].as_expression().unwrap();
        let v = self.expr(arg)?;
        let Ty::Shape(si) = v.ty.inner().clone() else {
            return err(c.span, "expected an object");
        };
        let sh = self.a.shapes[si as usize].clone();
        match prop {
            "keys" => {
                let arr = self.t();
                self.emit(format!(
                    "{arr} = call ptr @ts_array_new(i64 8, i64 {}, ptr null)",
                    sh.fields.len()
                ));
                let d = self.array_data(&arr);
                for (i, f) in sh.fields.iter().enumerate() {
                    let g = self.intern(&f.name);
                    let p = self.t();
                    self.emit(format!("{p} = getelementptr inbounds ptr, ptr {d}, i64 {i}"));
                    self.emit(format!("store ptr {g}, ptr {p}"));
                }
                Ok(Val { v: arr, ty: Ty::Array(Box::new(Ty::Str)), repr: Repr::F64 })
            }
            "values" => {
                let elem = sh.fields.first().map(|f| f.ty.clone()).unwrap_or(Ty::Num);
                let er = elem_repr_of(&elem);
                let ell = elem.ll_repr(er);
                let (esz, _) = elem.layout(er);
                let arr = self.t();
                self.emit(format!(
                    "{arr} = call ptr @ts_array_new(i64 {esz}, i64 {}, ptr null)",
                    sh.fields.len()
                ));
                let d = self.array_data(&arr);
                for (i, f) in sh.fields.iter().enumerate() {
                    let sp = self.t();
                    self.emit(format!(
                        "{sp} = getelementptr inbounds %S.{si}, ptr {}, i32 0, i32 {i}",
                        v.v
                    ));
                    let fv = self.load(&sp, f.ty.ll_repr(f.repr));
                    let p = self.t();
                    self.emit(format!("{p} = getelementptr inbounds {ell}, ptr {d}, i64 {i}"));
                    self.emit(format!("store {ell} {fv}, ptr {p}"));
                }
                Ok(Val { v: arr, ty: Ty::Array(Box::new(elem)), repr: Repr::F64 })
            }
            "entries" => {
                // The key list is a compile-time constant, so each `[key,
                // value]` pair is built directly.
                let vt = sh.fields.first().map(|f| f.ty.clone()).unwrap_or(Ty::Num);
                let elems = vec![Ty::Str, vt];
                let ti = self.tuple_layout(&elems, c.span)?;
                let tsh = self.a.shapes[ti as usize].clone();
                let arr = self.t();
                self.emit(format!(
                    "{arr} = call ptr @ts_array_new(i64 8, i64 {}, ptr null)",
                    sh.fields.len()
                ));
                let d = self.array_data(&arr);
                for (i, f) in sh.fields.iter().enumerate() {
                    let tup = self.t();
                    self.emit(format!("{tup} = call ptr @ts_alloc(i64 {})", tsh.size));
                    let g = self.intern(&f.name);
                    let kp = self.t();
                    self.emit(format!(
                        "{kp} = getelementptr inbounds %S.{ti}, ptr {tup}, i32 0, i32 0"
                    ));
                    self.emit(format!("store ptr {g}, ptr {kp}"));
                    let sp = self.t();
                    self.emit(format!(
                        "{sp} = getelementptr inbounds %S.{si}, ptr {}, i32 0, i32 {i}",
                        v.v
                    ));
                    let fv = self.load(&sp, f.ty.ll_repr(f.repr));
                    let vp = self.t();
                    self.emit(format!(
                        "{vp} = getelementptr inbounds %S.{ti}, ptr {tup}, i32 0, i32 1"
                    ));
                    self.emit(format!("store {} {fv}, ptr {vp}", f.ty.ll_repr(f.repr)));
                    let op = self.t();
                    self.emit(format!("{op} = getelementptr inbounds ptr, ptr {d}, i64 {i}"));
                    self.emit(format!("store ptr {tup}, ptr {op}"));
                }
                Ok(Val {
                    v: arr,
                    ty: Ty::Array(Box::new(Ty::Tuple(elems))),
                    repr: Repr::F64,
                })
            }
            _ => err(c.span, format!("`Object.{prop}` is not implemented")),
        }
    }
}

impl<'a> Lower<'a> {
    /// Cases fall through to the next one unless a `break` intervenes, so each
    /// body is a block that branches to its successor by default. `continue`
    /// inside a switch belongs to the enclosing loop, not the switch.
    fn gen_switch(&mut self, s: &'a SwitchStatement<'a>) -> R<()> {
        let d = self.expr(&s.discriminant)?;
        let end = self.label("sw.end");
        let bodies: Vec<String> =
            (0..s.cases.len()).map(|_| self.label("sw.case")).collect();
        let mut default_target = end.clone();

        // Dispatch: compare in source order, `default` last.
        for (i, case) in s.cases.iter().enumerate() {
            let Some(test) = &case.test else {
                default_target = bodies[i].clone();
                continue;
            };
            let t = self.expr(test)?;
            let eq = if d.ty.inner() == &Ty::Str {
                let r = self.call_rt(
                    "ts_str_eq",
                    &[format!("ptr {}", d.v), format!("ptr {}", t.v)],
                    "i32",
                );
                let b = self.t();
                self.emit(format!("{b} = icmp ne i32 {r}, 0"));
                b
            } else {
                let want = d.repr.join(t.repr);
                let dv = self.coerce(d.clone(), want);
                let tv = self.coerce(t, want);
                let b = self.t();
                let op = if d.ty.is_num() && want == Repr::F64 { "fcmp oeq" } else { "icmp eq" };
                self.emit(format!("{b} = {op} {} {}, {}", dv.ll(), dv.v, tv.v));
                b
            };
            let next = self.label("sw.test");
            self.term(format!("br i1 {eq}, label %{}, label %{next}", bodies[i]));
            self.place(&next);
        }
        self.term(format!("br label %{default_target}"));

        let cont = self.loops.last().map(|(c, _, _, _)| c.clone()).unwrap_or_else(|| end.clone());
        self.loops.push((cont, end.clone(), self.try_depth, self.finallys.len()));
        let outer_break = std::mem::replace(&mut self.break_used, false);
        let mut falls_out = default_target == end;
        for (i, case) in s.cases.iter().enumerate() {
            self.place(&bodies[i]);
            for st in &case.consequent {
                self.stmt(st)?;
            }
            if i + 1 == s.cases.len() && !self.terminated {
                falls_out = true;
            }
            let next = bodies.get(i + 1).cloned().unwrap_or_else(|| end.clone());
            self.term(format!("br label %{next}"));
        }
        self.loops.pop();
        falls_out |= self.break_used;
        self.break_used = outer_break;
        if falls_out {
            self.place(&end);
        } else {
            self.terminated = true;
        }
        Ok(())
    }
}

impl<'a> Lower<'a> {
    /// An index read the prover could not place in range yields `undefined`
    /// rather than trapping, which is what JavaScript does and what the
    /// `T | undefined` type says.
    fn gen_checked_index(&mut self, m: &'a ComputedMemberExpression<'a>, elem: Ty) -> R<Val> {
        let obj = self.expr(&m.object)?;
        let idx = self.as_repr(&m.expression, Repr::Int)?;
        let er = elem_repr_of(&elem);
        let ll = elem.ll_repr(er);
        let len = self.array_len(&obj.v.clone());
        let inb = self.t();
        self.emit(format!("{inb} = icmp ult i64 {}, {len}", idx.v));
        let some = self.label("ix.some");
        let none = self.label("ix.none");
        let done = self.label("ix.done");
        self.term(format!("br i1 {inb}, label %{some}, label %{none}"));
        self.place(&some);
        let d = self.array_data(&obj.v.clone());
        let p = self.t();
        self.emit(format!("{p} = getelementptr inbounds {ll}, ptr {d}, i64 {}", idx.v));
        let tag = self.elem_tbaa(&elem, er);
        let raw = self.t();
        self.emit(format!("{raw} = load {ll}, ptr {p}{tag}"));
        let boxed = if elem.is_ptr() {
            raw
        } else {
            let b = self.t();
            self.emit(format!("{b} = call ptr @ts_alloc(i64 8)"));
            self.emit(format!("store {ll} {raw}, ptr {b}"));
            b
        };
        let sb = self.blk.clone();
        self.term(format!("br label %{done}"));
        self.place(&none);
        let nb = self.blk.clone();
        self.term(format!("br label %{done}"));
        self.place(&done);
        let phi = self.t();
        self.emit(format!("{phi} = phi ptr [ {boxed}, %{sb} ], [ null, %{nb} ]"));
        Ok(Val { v: phi, ty: elem.opt(), repr: Repr::F64 })
    }
}

impl<'a> Lower<'a> {
    fn gen_chain(
        &mut self,
        ch: &'a ChainExpression<'a>,
        _ty: &Ty,
        _whole: &'a Expression<'a>,
    ) -> R<Val> {
        match &ch.expression {
            ChainElement::StaticMemberExpression(m) => self.gen_static_member(m),
            ChainElement::ComputedMemberExpression(m) => {
                let ty = self.a.ty.get(&m.node_id()).cloned().unwrap_or(Ty::Num);
                if ty.is_opt() {
                    return self.gen_checked_index(m, ty.inner().clone());
                }
                let (p, elem, er) = self.index_slot(m, m.node_id(), false)?;
                let ll = elem.ll_repr(er);
                let v = self.t();
                self.emit(format!("{v} = load {ll}, ptr {p}"));
                Ok(Val { v, ty: elem, repr: er })
            }
            ChainElement::CallExpression(c) => self.gen_call(c),
            ChainElement::TSNonNullExpression(t) => {
                let v = self.expr(&t.expression)?;
                let want = v.ty.inner().clone();
                Ok(self.to_ty(v, &want, Repr::F64))
            }
            ChainElement::PrivateFieldExpression(p) => {
                err(p.span, "private fields are not supported")
            }
        }
    }

    fn gen_member_on(&mut self, obj: &Val, prop: &str, ty: &Ty, span: Span) -> R<Val> {
        match obj.ty.inner().clone() {
            Ty::Shape(si) => {
                let sh = self.a.shapes[si as usize].clone();
                let Some((idx, f)) = sh.field(prop) else {
                    return err(span, format!("object has no property `{prop}`"));
                };
                let (fty, frepr) = (f.ty.clone(), f.repr);
                let p = self.t();
                self.emit(format!(
                    "{p} = getelementptr inbounds %S.{si}, ptr {}, i32 0, i32 {idx}",
                    obj.v
                ));
                let v = self.load(&p, fty.ll_repr(frepr));
                Ok(Val { v, ty: fty, repr: frepr })
            }
            Ty::Class(c) => {
                let Some((idx, f)) = self.a.classes[&c].field(prop) else {
                    return err(span, format!("`{c}` has no field `{prop}`"));
                };
                let (fty, frepr) = (f.ty.clone(), f.repr);
                let p = self.t();
                let fi = self.field_index(&c, idx);
                self.emit(format!(
                    "{p} = getelementptr inbounds %C.{c}, ptr {}, i32 0, i32 {fi}",
                    obj.v
                ));
                let v = self.load(&p, fty.ll_repr(frepr));
                Ok(Val { v, ty: fty, repr: frepr })
            }
            Ty::Array(_) if prop == "length" => {
                let n = self.array_len(&obj.v.clone());
                Ok(Val { v: n, ty: Ty::Num, repr: Repr::Int })
            }
            Ty::Str if prop == "length" => {
                let n = self.call_rt("ts_str_u16_len", &[format!("ptr {}", obj.v)], "i64");
                Ok(Val { v: n, ty: Ty::Num, repr: Repr::Int })
            }
            Ty::Map(..) | Ty::Set(_) if prop == "size" => {
                let n = self.call_rt("ts_map_size", &[format!("ptr {}", obj.v)], "double");
                Ok(Val { v: n, ty: Ty::Num, repr: Repr::F64 })
            }
            t => {
                let _ = ty;
                err(span, format!("`{t}` has no property `{prop}`"))
            }
        }
    }
}

impl<'a> Lower<'a> {
    fn tuple_layout(&self, elems: &[Ty], span: Span) -> R<u32> {
        match self.a.tuple_shape.get(elems) {
            Some(i) => Ok(*i),
            None => err(span, "this tuple type has no layout"),
        }
    }

    /// `map.entries()` and `for...of` over a Map both need an array of
    /// `[K, V]` pairs. The runtime does not know the tuple layout, so the
    /// pairs are built here from the key and value snapshots.
    fn gen_map_entries(&mut self, map: &Val, k: &Ty, v: &Ty, span: Span) -> R<Val> {
        let elems = vec![k.clone(), v.clone()];
        let si = self.tuple_layout(&elems, span)?;
        let sh = self.a.shapes[si as usize].clone();
        let keys = self.call_rt("ts_map_keys", &[format!("ptr {}", map.v)], "ptr");
        let vals = self.call_rt("ts_map_values", &[format!("ptr {}", map.v)], "ptr");
        let len = self.array_len(&keys);
        let out = self.t();
        self.emit(format!("{out} = call ptr @ts_array_new(i64 8, i64 {len}, ptr null)"));
        let kd = self.array_data(&keys);
        let vd = self.array_data(&vals);
        let od = self.array_data(&out);

        let i_slot = self.alloca("ei", "i64");
        self.emit(format!("store i64 0, ptr {i_slot}"));
        let head = self.label("ent.head");
        let body = self.label("ent.body");
        let end = self.label("ent.end");
        self.term(format!("br label %{head}"));
        self.place(&head);
        let i = self.load(&i_slot, "i64");
        let c = self.t();
        self.emit(format!("{c} = icmp ult i64 {i}, {len}"));
        self.term(format!("br i1 {c}, label %{body}, label %{end}"));
        self.place(&body);
        let tup = self.t();
        self.emit(format!("{tup} = call ptr @ts_alloc(i64 {})", sh.size));
        // Keys and values are stored as raw 8-byte words; reinterpret each as
        // the tuple field's own type.
        for (slot, src, f) in [(0usize, &kd, &sh.fields[0]), (1, &vd, &sh.fields[1])] {
            let p = self.t();
            self.emit(format!("{p} = getelementptr inbounds i64, ptr {src}, i64 {i}"));
            let bits = self.load(&p, "i64");
            let val = self.from_bits(&bits, &f.ty, f.repr);
            let fp = self.t();
            self.emit(format!(
                "{fp} = getelementptr inbounds %S.{si}, ptr {tup}, i32 0, i32 {slot}"
            ));
            self.emit(format!("store {} {val}, ptr {fp}", f.ty.ll_repr(f.repr)));
        }
        let op = self.t();
        self.emit(format!("{op} = getelementptr inbounds ptr, ptr {od}, i64 {i}"));
        self.emit(format!("store ptr {tup}, ptr {op}"));
        let inc = self.t();
        self.emit(format!("{inc} = add nuw nsw i64 {i}, 1"));
        self.emit(format!("store i64 {inc}, ptr {i_slot}"));
        self.term(format!("br label %{head}"));
        self.place(&end);
        Ok(Val {
            v: out,
            ty: Ty::Array(Box::new(Ty::Tuple(elems))),
            repr: Repr::F64,
        })
    }
}

// ------------------------------------------------------------ class layout

impl<'a> Lower<'a> {
    /// Field index inside the LLVM struct: polymorphic objects reserve slot 0
    /// for the vtable pointer.
    fn field_index(&self, class: &str, idx: usize) -> usize {
        if self.a.classes[class].polymorphic { idx + 1 } else { idx }
    }

    fn store_vtable(&mut self, class: &str, obj: &str) {
        let c = &self.a.classes[class];
        if !c.polymorphic || c.vslots.is_empty() {
            return;
        }
        let p = self.t();
        self.emit(format!(
            "{p} = getelementptr inbounds %C.{class}, ptr {obj}, i32 0, i32 0"
        ));
        self.emit(format!("store ptr @vt.{class}, ptr {p}"));
    }

    /// Dispatches a method call. A class with no subclasses is called directly;
    /// otherwise the vtable slot is loaded and called indirectly.
    fn gen_class_call(
        &mut self,
        class: &str,
        prop: &str,
        obj: &Val,
        args: Vec<String>,
        span: Span,
    ) -> R<Val> {
        let ci = self.a.classes[class].clone();
        let Some(sig) = ci.methods.get(prop).cloned() else {
            return err(span, format!("`{class}` has no method `{prop}`"));
        };
        let virtualisable = ci.polymorphic
            && self
                .a
                .class_order
                .iter()
                .any(|n| n != class && crate::infer::Infer::derives_from(self.a, n, class));
        if !virtualisable {
            return self.emit_call(&sig.ll_name, args, sig.ret, sig.ret_repr);
        }
        let Some(slot) = ci.vslots.iter().position(|s| s == prop) else {
            return self.emit_call(&sig.ll_name, args, sig.ret, sig.ret_repr);
        };
        let vp = self.t();
        self.emit(format!(
            "{vp} = getelementptr inbounds %C.{class}, ptr {}, i32 0, i32 0",
            obj.v
        ));
        let vt = self.load(&vp, "ptr");
        let ep = self.t();
        self.emit(format!("{ep} = getelementptr inbounds ptr, ptr {vt}, i64 {slot}"));
        let f = self.load(&ep, "ptr");
        if sig.ret == Ty::Void {
            self.emit(format!("call void {f}({})", args.join(", ")));
            Ok(Val { v: String::new(), ty: Ty::Void, repr: Repr::F64 })
        } else {
            let t = self.t();
            self.emit(format!(
                "{t} = call {} {f}({})",
                sig.ret.ll_repr(sig.ret_repr),
                args.join(", ")
            ));
            Ok(Val { v: t, ty: sig.ret, repr: sig.ret_repr })
        }
    }

    fn gen_accessor_call(&mut self, sig: &FnSig, obj: &Val, extra: Option<Val>) -> R<Val> {
        let mut args = vec![format!("ptr {}", obj.v)];
        if let Some(v) = extra {
            args.push(v.arg());
        }
        self.emit_call(&sig.ll_name, args, sig.ret.clone(), sig.ret_repr)
    }
}
